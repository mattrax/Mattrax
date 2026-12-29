//! The audit event stream: events as the server commits them, reconnecting with
//! `Last-Event-ID` when the connection drops.
//!
//! [`AuditStream::next`] returns the next event. A dropped connection or a
//! transient refusal (a network error, a server error, or `429`) is retried
//! after [`sse::reconnect_delay`], resuming after the last event returned. The
//! backoff restarts once a connection has delivered an event. Any other refusal,
//! and a failure event from the server, ends the stream with the problem.
//!
//! Connections come from a [`Source`], which makes the requests. This module
//! decides what each answer means.

use std::collections::VecDeque;
use std::future::Future;
use std::pin::Pin;

use futures_util::StreamExt as _;
use http::StatusCode;
use mttx_api::{Problem, StreamAuditEventsError};
use mttx_domain::TenantId;
use mttx_domain::audit::AuditEvent;
use mttx_egress::{BodyStream, StreamingResponse};

use crate::error::{ApiFailure, CallError, Error, typed_failure};
use crate::remote::sse::{self, Frame, Item, Reader};

/// Whether a refused connection is worth trying again: the server or the
/// network failed, or the server asked for fewer requests.
pub fn is_transient(status: StatusCode) -> bool {
    status.is_server_error() || status == StatusCode::TOO_MANY_REQUESTS
}

/// Opens connections to a tenant's audit stream.
pub(crate) trait Source: Send + Sync {
    /// Opens a connection to the tenant's stream, resuming after `last_event_id`
    /// when one is given. An `Err` is not a connection attempt (credentials that
    /// can't be used, a request that can't be built) and ends the stream.
    fn open<'a>(
        &'a self,
        tenant: &'a TenantId,
        query: Option<&'a str>,
        last_event_id: Option<&'a str>,
    ) -> OpenFuture<'a>;
}

pub(crate) type OpenFuture<'a> = Pin<Box<dyn Future<Output = Result<Opened, Error>> + Send + 'a>>;

/// What opening a connection got back.
pub(crate) enum Opened {
    /// The server answered. Its status decides whether the body is read, retried or refused.
    Answered(StreamingResponse),
    /// No answer came, so the connection is retried.
    Unreachable,
}

/// The tenant's audit events as they are committed. Connects when first read.
pub struct AuditStream<'a> {
    source: &'a dyn Source,
    tenant: TenantId,
    query: Option<String>,
    /// The ID of the last event returned, sent as `Last-Event-ID` on a reconnect.
    last_event_id: Option<String>,
    connection: Option<Connection>,
    /// Reconnects since a connection last delivered an event.
    attempts: u32,
}

/// One open connection and what has been read from it.
struct Connection {
    body: BodyStream,
    reader: Reader,
    frames: VecDeque<Frame>,
    /// Whether this connection has returned an event, which restarts the backoff when it ends.
    delivered: bool,
}

/// Why a connection couldn't be made: retry it, or stop with the failure.
enum Refused {
    Retry,
    Stop(CallError<StreamAuditEventsError>),
}

impl<'a> AuditStream<'a> {
    pub(crate) fn new(
        source: &'a dyn Source,
        tenant: TenantId,
        query: Option<String>,
        last_event_id: Option<String>,
    ) -> Self {
        Self {
            source,
            tenant,
            query,
            last_event_id,
            connection: None,
            attempts: 0,
        }
    }

    /// The next event. Waits through dropped connections. Ends with an error when
    /// the server refuses the stream or ends it with a failure.
    pub async fn next(&mut self) -> Result<AuditEvent, CallError<StreamAuditEventsError>> {
        loop {
            if let Some(connection) = self.connection.as_mut()
                && let Some(frame) = connection.frames.pop_front()
            {
                match sse::decode(&frame) {
                    Ok(Some(Item::Event(event))) => {
                        let event = *event;
                        connection.delivered = true;
                        self.last_event_id = Some(event.id.to_string());
                        return Ok(event);
                    }
                    Ok(Some(Item::Failure(problem))) => {
                        let status = StatusCode::from_u16(problem.status)
                            .unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
                        return Err(stream_failure(status, frame.data.as_bytes()));
                    }
                    Ok(None) => {}
                    Err(error) => {
                        return Err(CallError::Other(Error::Other(format!(
                            "could not read an audit event: {error}"
                        ))));
                    }
                }
                continue;
            }
            if self.connection.is_none() {
                match self.connect().await {
                    Ok(connection) => self.connection = Some(connection),
                    Err(Refused::Retry) => {
                        self.wait().await;
                        continue;
                    }
                    Err(Refused::Stop(error)) => return Err(error),
                }
            }
            let Some(connection) = self.connection.as_mut() else {
                continue;
            };
            match connection.body.next().await {
                Some(Ok(bytes)) => {
                    let frames = connection.reader.push(&bytes);
                    connection.frames.extend(frames);
                }
                Some(Err(_)) | None => self.lost().await,
            }
        }
    }

    /// Ends a connection that dropped. It restarts the backoff if it had delivered
    /// events, then waits before the next attempt.
    async fn lost(&mut self) {
        if self
            .connection
            .take()
            .is_some_and(|connection| connection.delivered)
        {
            self.attempts = 0;
        }
        self.wait().await;
    }

    async fn wait(&mut self) {
        let delay = sse::reconnect_delay(self.attempts);
        self.attempts = self.attempts.saturating_add(1);
        tokio::time::sleep(delay).await;
    }

    async fn connect(&self) -> Result<Connection, Refused> {
        let opened = self
            .source
            .open(
                &self.tenant,
                self.query.as_deref(),
                self.last_event_id.as_deref(),
            )
            .await
            .map_err(|error| Refused::Stop(CallError::Other(error)))?;
        let response = match opened {
            Opened::Answered(response) => response,
            Opened::Unreachable => return Err(Refused::Retry),
        };
        if response.status.is_success() {
            return Ok(Connection {
                body: response.body,
                reader: Reader::default(),
                frames: VecDeque::new(),
                delivered: false,
            });
        }
        if is_transient(response.status) {
            return Err(Refused::Retry);
        }
        let body = read_all(response.body).await;
        Err(Refused::Stop(stream_failure(response.status, &body)))
    }
}

/// A failed stream request or stream failure, as the stream's typed error. A
/// session that expired is an expired session; a problem the endpoint doesn't
/// declare is reported by its code and detail.
fn stream_failure(status: StatusCode, body: &[u8]) -> CallError<StreamAuditEventsError> {
    if let Ok(error) = serde_json::from_slice::<StreamAuditEventsError>(body) {
        return CallError::Api(Box::new(ApiFailure { status, error }));
    }
    match serde_json::from_slice::<Problem>(body) {
        Ok(problem) if problem.code == "session-expired" => {
            CallError::Other(Error::SessionExpired {
                detail: problem.detail,
            })
        }
        Ok(problem) => CallError::Other(Error::Other(format!(
            "{}: {}",
            problem.code, problem.detail
        ))),
        Err(_) => typed_failure(status, body),
    }
}

async fn read_all(mut body: BodyStream) -> Vec<u8> {
    let mut bytes = Vec::new();
    while let Some(Ok(chunk)) = body.next().await {
        bytes.extend_from_slice(&chunk);
    }
    bytes
}

#[cfg(test)]
#[allow(
    clippy::disallowed_types,
    reason = "the scripted source keeps its connections in memory"
)]
mod tests {
    use std::collections::VecDeque;
    use std::sync::Mutex;

    use bytes::Bytes;
    use futures_util::stream;
    use http::{HeaderMap, StatusCode};
    use mttx_domain::audit::{AuditActor, AuditData, AuditEvent, Outcome, SystemTask};
    use mttx_domain::{TenantId, Timestamp};
    use mttx_egress::StreamingResponse;

    use super::{AuditStream, OpenFuture, Opened, Source, is_transient};

    const TENANT: &str = "tnt_01K00000000000000000000000";

    #[tear_pbt::test]
    fn only_server_errors_and_rate_limits_are_retried(code: u16) {
        let Ok(status) = StatusCode::from_u16(code.max(100)) else {
            return;
        };
        let retried = status.is_server_error() || status == StatusCode::TOO_MANY_REQUESTS;
        assert_eq!(is_transient(status), retried);
        if status.is_client_error() && status != StatusCode::TOO_MANY_REQUESTS {
            assert!(!is_transient(status), "{status} must not be retried");
        }
    }

    struct Scripted {
        answers: Mutex<VecDeque<Opened>>,
        opens: Mutex<Vec<Option<String>>>,
    }

    impl Source for Scripted {
        fn open<'a>(
            &'a self,
            _tenant: &'a TenantId,
            _query: Option<&'a str>,
            last_event_id: Option<&'a str>,
        ) -> OpenFuture<'a> {
            self.opens
                .lock()
                .expect("the opens")
                .push(last_event_id.map(str::to_owned));
            let answer = self
                .answers
                .lock()
                .expect("the answers")
                .pop_front()
                .expect("an answer for every open");
            Box::pin(async move { Ok(answer) })
        }
    }

    fn event(id: &str) -> String {
        let event = AuditEvent::new(
            id.parse().expect("an audit event id"),
            TENANT.parse().expect("a tenant id"),
            Timestamp::from_unix_timestamp(0).expect("a timestamp"),
            AuditActor::System {
                task: SystemTask::Purge,
            },
            None,
            Outcome::Success,
            AuditData::TenantCreated {
                name: "Acme".to_owned(),
            },
        );
        let json = serde_json::to_string(&event).expect("an event");
        format!("id: {id}\ndata: {json}\n\n")
    }

    fn answer(status: StatusCode, text: String) -> Opened {
        Opened::Answered(StreamingResponse {
            status,
            headers: HeaderMap::new(),
            body: Box::pin(stream::iter(vec![Ok::<Bytes, mttx_egress::Error>(
                Bytes::from(text),
            )])),
        })
    }

    #[tokio::test(start_paused = true)]
    async fn a_dropped_connection_resumes_after_its_last_event_and_restarts_the_backoff() {
        const FIRST: &str = "aud_01K00000000000000000000001";
        const SECOND: &str = "aud_01K00000000000000000000002";
        let source = Scripted {
            answers: Mutex::new(VecDeque::from(vec![
                Opened::Unreachable,
                Opened::Unreachable,
                answer(StatusCode::OK, event(FIRST)),
                answer(StatusCode::OK, event(SECOND)),
            ])),
            opens: Mutex::new(Vec::new()),
        };
        let tenant = TENANT.parse().expect("a tenant id");
        let mut stream = AuditStream::new(&source, tenant, None, None);

        let first = stream.next().await.expect("the first event");
        assert_eq!(first.id.to_string(), FIRST);
        assert_eq!(
            stream.attempts, 2,
            "two refused connections were waited out"
        );

        let second = stream.next().await.expect("the event after the drop");
        assert_eq!(second.id.to_string(), SECOND);
        assert_eq!(
            stream.attempts, 1,
            "the drop after a delivered event restarts the backoff, so only the wait after it counts"
        );

        let opened = source.opens.into_inner().expect("the opens");
        assert_eq!(opened, [None, None, None, Some(FIRST.to_owned())]);
    }
}
