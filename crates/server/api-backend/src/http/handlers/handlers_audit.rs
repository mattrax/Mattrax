//! The audit log's endpoints: listing events, reading one, and streaming them as they are committed.
//!
//! What a query matches and where a stream resumes are decided in `mttx_domain::audit`. This module reads
//! the depot, re-checks access on every poll of a stream, and sends what those decisions say.

use mttx_authz::Authority;
use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Duration;

use futures_util::stream;
use mttx_api::{
    Audit, AuditEventPath, AuditPage, AuditQueryIssue, AuditRead, GET_AUDIT_EVENT, Grant,
    LIST_AUDIT_EVENTS, Problem, STREAM_AUDIT_EVENTS,
};
use mttx_authz::{Granted, Identity};
use mttx_depot::AuditCursor;
use mttx_domain::audit::{AuditEvent, AuditFilter, Follow, Start, query};
use mttx_domain::{AuditEventId, TenantId, Timestamp};
use ruse::{Event, Group, Handled, Responses, Sse, StatusCode};
use ruse_openapi::OpenAPI;

use crate::http::sign_in::auth::{TenantLayer, session_secret, stream_access};
use crate::http_util::OrInternal as _;
use crate::http_util::{internal_problem, problem, problem_with};
use crate::state::ApiState;

const DEFAULT_LIMIT: u32 = 100;
const MAX_LIMIT: u32 = 500;
/// The most events one read asks the depot for. A stream's poll delivers at most this many, and reads on
/// without waiting while a read is full.
const PAGE: usize = 500;
/// The most pages one poll reads. A pass with more follows on the next poll, without waiting.
const PAGES_PER_POLL: usize = 8;
/// How long a stream waits between polls of the log.
const POLL_INTERVAL: Duration = Duration::from_secs(1);
/// How long a stream stays quiet before a comment keeps its connection open.
const KEEP_ALIVE: Duration = Duration::from_secs(15);
const LAST_EVENT_ID: &str = "last-event-id";

pub fn audit(state: Arc<ApiState>, authority: Authority) -> Group<Audit> {
    Group::<Audit>::new()
        .annotate(OpenAPI::Description(
            "Read the tenant's audit log: changes, administrator actions, sign-ins, sensitive reads and device check-ins, each with who made it and where from. Reads of the log are not recorded in it.",
        ))
        .with(list_audit_events(Arc::clone(&state), authority.clone()))
        .with(stream_audit_events(Arc::clone(&state), authority.clone()))
        .with(get_audit_event(state, authority.clone()))
}

/// The filter a query names, or the `invalid-audit-query` problem that says where it stopped parsing.
fn parse_filter(q: Option<&str>, now: Timestamp) -> Result<AuditFilter, Box<Problem>> {
    query::parse(q.unwrap_or_default(), now).map_err(|error| {
        Problem::new(
            StatusCode::BAD_REQUEST,
            "invalid-audit-query",
            error.to_string(),
        )
        .with_query(AuditQueryIssue {
            position: u32::try_from(error.position).unwrap_or(u32::MAX),
            message: error.message,
            suggestion: error.suggestion,
        })
        .into()
    })
}

fn list_audit_events(state: Arc<ApiState>, authority: Authority) -> Handled<Audit> {
    let layer = TenantLayer::<AuditRead>::new(&state, &authority);
    LIST_AUDIT_EVENTS.handle_with((layer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let grant: &Grant<AuditRead> = req.provided.get();
            let filter = parse_filter(req.query.q.as_deref(), state.now())
                .map_err(|problem| problem_with(*problem, &[]))?;
            let cursor = match req.query.cursor.as_deref() {
                Some(text) => Some(AuditCursor::decode(text).map_err(|_| {
                    problem(
                        StatusCode::BAD_REQUEST,
                        "invalid-cursor",
                        "the cursor isn't one a previous page returned; start again without a cursor",
                    )
                })?),
                None => None,
            };
            let limit = req.query.limit.unwrap_or(DEFAULT_LIMIT).clamp(1, MAX_LIMIT);
            let page = state
                .store.depot
                .audit_list(grant.tenant(), &filter, cursor, limit)
                .await
                .or_internal()?;
            Ok(Responses::new(AuditPage {
                items: page.items,
                next_cursor: page.next.as_ref().map(AuditCursor::encode),
            }))
        }
    })
}

fn get_audit_event(state: Arc<ApiState>, authority: Authority) -> Handled<Audit> {
    let layer = TenantLayer::<AuditRead>::new(&state, &authority);
    GET_AUDIT_EVENT.handle_with((layer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let grant: &Grant<AuditRead> = req.provided.get();
            let AuditEventPath { event, .. } = req.path;
            let found = state
                .store
                .depot
                .audit_get(grant.tenant(), &event)
                .await
                .or_internal()?
                .ok_or_else(|| {
                    problem(
                        StatusCode::NOT_FOUND,
                        "audit-event-not-found",
                        "audit event not found",
                    )
                })?;
            Ok(Responses::new(found))
        }
    })
}

fn stream_audit_events(state: Arc<ApiState>, authority: Authority) -> Handled<Audit> {
    let layer = TenantLayer::<AuditRead>::new(&state, &authority);
    STREAM_AUDIT_EVENTS.handle_with((layer,), move |req| {
        let state = Arc::clone(&state);
        let authority = authority.clone();
        async move {
            let grant: &Grant<AuditRead> = req.provided.get();
            let filter = parse_filter(req.query.q.as_deref(), state.now())
                .map_err(|problem| problem_with(*problem, &[]))?;
            let raw = req.raw();
            let now = state.now();
            let tenant = grant.tenant().clone();
            let follow = match raw.headers.get(LAST_EVENT_ID) {
                None => Follow::start(now, Start::Now),
                Some(value) => {
                    let found = match value.to_str().ok().map(AuditEventId::parse) {
                        Some(Ok(id)) => state
                            .store
                            .depot
                            .audit_get(&tenant, &id)
                            .await
                            .or_internal()?,
                        _ => None,
                    };
                    match found {
                        Some(event) => Follow::start(now, Start::After(&event)),
                        None => Follow::start(now, Start::Unknown),
                    }
                }
            };
            let tail = Tail {
                state: Arc::clone(&state),
                authority: authority.clone(),
                tenant,
                filter,
                identity: grant.principal().clone(),
                path: raw.uri.path().to_owned(),
                secret: session_secret(&raw.headers),
                follow,
                pending: VecDeque::new(),
                polled: false,
                more: false,
                done: false,
            };
            let events = stream::unfold(tail, next_event);
            Ok(Responses::new(Sse::new(events).keep_alive(KEEP_ALIVE)))
        }
    })
}

/// One stream's state between polls.
struct Tail {
    state: Arc<ApiState>,
    authority: Authority,
    tenant: TenantId,
    filter: AuditFilter,
    identity: Identity,
    path: String,
    secret: Option<String>,
    follow: Follow,
    /// Events the last poll delivered that haven't been sent yet.
    pending: VecDeque<AuditEvent>,
    /// Whether a poll has happened, so the next one waits first.
    polled: bool,
    /// Whether the last poll stopped with pages still to read, so the next one follows without waiting.
    more: bool,
    /// Set after the stream ends with a failure.
    done: bool,
}

impl Tail {
    /// Re-checks access, reads the log from where the stream is, and returns the events to send.
    async fn poll(&mut self) -> Result<(Vec<AuditEvent>, bool), Box<Problem>> {
        stream_access::<AuditRead>(
            &self.state,
            &self.tenant,
            &self.identity,
            self.secret.as_deref(),
            &self.path,
            self.authority.clone(),
        )
        .await?;
        let mut fresh = Vec::new();
        let mut more = false;
        for _ in 0..PAGES_PER_POLL {
            let read = self.follow.next_read();
            let after = read.after.map(|(at, id)| AuditCursor { at, id });
            let page = self
                .state
                .store
                .depot
                .audit_since(
                    &self.tenant,
                    &self.filter,
                    read.from,
                    after.as_ref(),
                    u32::try_from(PAGE).unwrap_or(u32::MAX),
                )
                .await
                .map_err(internal_problem)?;
            let step = self.follow.accept(&page, page.len() >= PAGE);
            fresh.extend(step.fresh);
            more = step.more;
            if !more {
                break;
            }
        }
        Ok((fresh, more))
    }
}

/// The next event of a stream, or its failure, which ends it.
async fn next_event(mut tail: Tail) -> Option<(Result<Event<AuditEvent>, Problem>, Tail)> {
    loop {
        if tail.done {
            return None;
        }
        if let Some(event) = tail.pending.pop_front() {
            let id = event.id.to_string();
            return Some((Ok(Event::new(event).id(id)), tail));
        }
        if tail.polled && !tail.more {
            tail.state.sleep(POLL_INTERVAL).await;
        }
        tail.polled = true;
        match tail.poll().await {
            Ok((fresh, more)) => {
                tail.pending.extend(fresh);
                tail.more = more;
            }
            Err(problem) => {
                tail.done = true;
                return Some((Err(*problem), tail));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unparseable_query_names_where_it_stopped() {
        let now = Timestamp::from_unix_timestamp(1_800_000_000).expect("in range");
        let problem = parse_filter(Some("kind:device.sync knd:x"), now).expect_err("invalid");
        assert_eq!(problem.code, "invalid-audit-query");
        assert_eq!(problem.status, 400);
        assert!(problem.query.is_some());
    }

    #[test]
    fn an_empty_query_matches_every_event() {
        let now = Timestamp::from_unix_timestamp(1_800_000_000).expect("in range");
        assert_eq!(parse_filter(None, now), Ok(AuditFilter::All));
        assert_eq!(parse_filter(Some("  "), now), Ok(AuditFilter::All));
    }
}
