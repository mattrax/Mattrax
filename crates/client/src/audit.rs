//! The audit event stream: events as the server commits them, reconnecting with
//! `Last-Event-ID` when the connection drops.
//!
//! [`AuditStream::next`] returns the next event. A dropped connection or a
//! transient refusal (a network error, a server error, or `429`) is retried
//! after [`sse::reconnect_delay`], resuming after the last event returned. The
//! backoff restarts once a connection has delivered an event. Any other refusal,
//! and a failure event from the server, ends the stream with the problem.

use std::collections::VecDeque;

use futures_util::StreamExt as _;
use http::header::ACCEPT;
use http::{HeaderName, HeaderValue, Method, StatusCode};
use mttx_api::StreamAuditEventsError;
use mttx_domain::TenantId;
use mttx_domain::audit::AuditEvent;
use mttx_egress::{BodyStream, Policy, Request};
use url::Url;

use crate::client::{Client, stream_failure};
use crate::error::{CallError, Error};
use crate::sse::{self, Frame, Item, Reader};
use crate::transport::apply_auth;

const LAST_EVENT_ID: HeaderName = HeaderName::from_static("last-event-id");

/// Whether a refused connection is worth trying again: the server or the
/// network failed, or the server asked for fewer requests.
pub fn is_transient(status: StatusCode) -> bool {
    status.is_server_error() || status == StatusCode::TOO_MANY_REQUESTS
}

/// The tenant's audit events as they are committed. Connects when first read.
pub struct AuditStream<'a> {
    client: &'a Client,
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
        client: &'a Client,
        tenant: TenantId,
        query: Option<String>,
        last_event_id: Option<String>,
    ) -> Self {
        Self {
            client,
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
        let auth = self
            .client
            .current_auth()
            .await
            .map_err(|error| Refused::Stop(CallError::Other(error)))?;
        let mut url = Url::parse(&format!(
            "{}/tenants/{}/audit/stream",
            self.client.api_base(),
            self.tenant
        ))
        .map_err(|error| Refused::Stop(CallError::Other(Error::Other(error.to_string()))))?;
        if let Some(query) = &self.query {
            url.query_pairs_mut().append_pair("q", query);
        }
        let mut request = Request::new(Method::GET, url);
        request
            .headers
            .insert(ACCEPT, HeaderValue::from_static("text/event-stream"));
        if let Some(id) = &self.last_event_id
            && let Ok(value) = HeaderValue::from_str(id)
        {
            request.headers.insert(LAST_EVENT_ID, value);
        }
        apply_auth(&mut request, &auth, self.client.context())
            .map_err(|error| Refused::Stop(CallError::Other(error)))?;

        let response = self
            .client
            .context()
            .egress
            .send_streaming(Policy::Trusted, request)
            .await
            .map_err(|_| Refused::Retry)?;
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
        let status = response.status;
        let body = read_all(response.body).await;
        Err(Refused::Stop(stream_failure(status, &body)))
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
mod tests {
    use http::StatusCode;

    use super::is_transient;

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
}
