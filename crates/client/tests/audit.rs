#![allow(
    clippy::unwrap_used,
    clippy::disallowed_types,
    reason = "tests fail loudly when their setup is wrong; the scripted server keeps its requests in memory"
)]

mod support;

use std::sync::{Arc, Mutex};

use bytes::Bytes;
use http::header::CONTENT_TYPE;
use http::{HeaderMap, HeaderValue, StatusCode};
use mttx_api::{GetAuditEventError, ListAuditEventsError};
use mttx_client::{CallError, Client, Context, DpopKey, Files, StoredCredential, StoredKey};
use mttx_config_schema::ProviderIdentity;
use mttx_domain::audit::{AuditActor, AuditData, AuditEvent, Outcome, SystemTask};
use mttx_domain::{AuditEventId, TenantId, Timestamp};
use mttx_egress::{Egress, Policy, Request, Response, SendFuture};
use serde_json::{Value, json};
use support::{FixedEntropy, MemoryFiles, clock_at};

const SERVER: &str = "https://mattrax.test";
const TENANT: &str = "tnt_01K00000000000000000000000";
const FIRST: &str = "aud_01K00000000000000000000001";
const SECOND: &str = "aud_01K00000000000000000000002";
const MISSING: &str = "aud_01K00000000000000000000009";

fn event(id: &str, at: i64) -> Value {
    let event = AuditEvent::new(
        id.parse().unwrap(),
        TENANT.parse().unwrap(),
        Timestamp::from_unix_timestamp(at).unwrap(),
        AuditActor::System {
            task: SystemTask::Purge,
        },
        None,
        Outcome::Success,
        AuditData::TenantCreated {
            name: "Acme".to_owned(),
        },
    );
    serde_json::to_value(event).unwrap()
}

/// A server that answers the audit routes from fixed pages, and records each request's path and query.
struct Scripted {
    seen: Mutex<Vec<String>>,
}

impl Scripted {
    fn answer(&self, path: &str, query: &str) -> (StatusCode, Value) {
        let audit = format!("/api/v1/tenants/{TENANT}/audit");
        match (path, query) {
            (p, "limit=1") if p == audit => (
                StatusCode::OK,
                json!({ "items": [event(FIRST, 1_800_000_200)], "next_cursor": "cursor-2" }),
            ),
            (p, "cursor=cursor-2&limit=1") if p == audit => (
                StatusCode::OK,
                json!({ "items": [event(SECOND, 1_800_000_100)], "next_cursor": null }),
            ),
            (p, q) if p == audit && q.starts_with("q=knd") => (
                StatusCode::BAD_REQUEST,
                json!({
                    "type": "about:blank#invalid-audit-query",
                    "title": "Bad Request",
                    "status": 400,
                    "detail": "the filter isn't valid",
                    "code": "invalid-audit-query",
                    "query": { "position": 0, "message": "unknown key 'knd'", "suggestion": "kind" },
                }),
            ),
            (p, "") if p == format!("{audit}/{FIRST}") => {
                (StatusCode::OK, event(FIRST, 1_800_000_200))
            }
            (p, "") if p == format!("{audit}/{MISSING}") => (
                StatusCode::NOT_FOUND,
                json!({
                    "type": "about:blank#audit-event-not-found",
                    "title": "Not Found",
                    "status": 404,
                    "detail": "no such event",
                    "code": "audit-event-not-found",
                }),
            ),
            _ => (
                StatusCode::INTERNAL_SERVER_ERROR,
                json!({ "code": "unexpected" }),
            ),
        }
    }
}

impl Egress for Scripted {
    fn send(&self, _policy: Policy, request: Request) -> SendFuture<'_> {
        let path = request.url.path().to_owned();
        let query = request.url.query().unwrap_or_default().to_owned();
        self.seen.lock().unwrap().push(format!("{path}?{query}"));
        let (status, body) = self.answer(&path, &query);
        let mut headers = HeaderMap::new();
        headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
        let response = Response {
            status,
            headers,
            body: Bytes::from(serde_json::to_vec(&body).unwrap()),
        };
        Box::pin(async move { Ok(response) })
    }
}

fn client(scripted: Arc<Scripted>) -> Client {
    let clock = clock_at(1_800_000_000);
    let context = Context {
        clock,
        entropy: Arc::new(FixedEntropy(7)),
        egress: scripted,
        files: Arc::new(MemoryFiles::new(clock_at(1_800_000_000))) as Arc<dyn Files>,
        credentials_path: "/virtual/mattrax/credentials.json".into(),
        oidc_token: None,
        github_oidc: None,
        services_url: None,
    };
    let key = DpopKey::generate(&FixedEntropy(9)).unwrap();
    let stored = StoredCredential {
        email: Some("ada@example.com".to_owned()),
        subject: "subject-1".to_owned(),
        token: "session-token".to_owned(),
        key: StoredKey::from_key(&key),
    };
    let identity: ProviderIdentity = "oidc:https://idp.example#mdm".parse().unwrap();
    Client::with_credential(SERVER, context, Some((identity, stored)))
}

fn tenant() -> TenantId {
    TENANT.parse().unwrap()
}

#[tokio::test]
async fn a_page_is_listed_with_its_query_limit_and_cursor() {
    let scripted = Arc::new(Scripted {
        seen: Mutex::default(),
    });
    let client = client(scripted.clone());

    let first = client
        .audit_list(&tenant(), None, None, Some(1))
        .await
        .unwrap();
    assert_eq!(first.items[0].id.to_string(), FIRST);
    let cursor = first.next_cursor.clone().expect("a next page");

    let second = client
        .audit_list(&tenant(), None, Some(cursor), Some(1))
        .await
        .unwrap();
    assert_eq!(second.items[0].id.to_string(), SECOND);
    assert_eq!(second.next_cursor, None);

    assert_eq!(
        *scripted.seen.lock().unwrap(),
        [
            format!("/api/v1/tenants/{TENANT}/audit?limit=1"),
            format!("/api/v1/tenants/{TENANT}/audit?cursor=cursor-2&limit=1"),
        ]
    );
}

#[tokio::test]
async fn an_invalid_query_comes_back_with_where_it_stopped_and_a_suggestion() {
    let client = client(Arc::new(Scripted {
        seen: Mutex::default(),
    }));

    let error = client
        .audit_list(&tenant(), Some("knd:x".to_owned()), None, None)
        .await
        .unwrap_err();
    let CallError::Api(failure) = error else {
        panic!("expected a typed error");
    };
    let ListAuditEventsError::InvalidAuditQuery { query, .. } = failure.error else {
        panic!("expected invalid-audit-query");
    };
    assert_eq!(query.position, 0);
    assert_eq!(query.suggestion.as_deref(), Some("kind"));
}

#[tokio::test]
async fn an_event_is_read_by_its_id_and_a_missing_one_is_not_found() {
    let client = client(Arc::new(Scripted {
        seen: Mutex::default(),
    }));

    let found = client
        .audit_get(&tenant(), &FIRST.parse::<AuditEventId>().unwrap())
        .await
        .unwrap();
    assert_eq!(found.id.to_string(), FIRST);

    let error = client
        .audit_get(&tenant(), &MISSING.parse::<AuditEventId>().unwrap())
        .await
        .unwrap_err();
    let CallError::Api(failure) = error else {
        panic!("expected a typed error");
    };
    assert!(matches!(
        failure.error,
        GetAuditEventError::AuditEventNotFound { .. }
    ));
}
