#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::disallowed_macros,
    reason = "test code reads the wall clock and OS randomness"
)]
#![allow(clippy::unwrap_used)]

//! The audit log's endpoints: listing, reading, refusing, and streaming events as they are committed.

use std::time::Duration;

use bytes::Bytes;
use http::StatusCode;
use mttx_config_schema::ResolvedConfig;
use mttx_domain::AuditEventId;
use mttx_domain::Clock;
use mttx_domain::TenantId;
use mttx_domain::audit::{
    AuditActor, AuditData, AuditEvent, AuditFilter, AuditKind, Outcome, SystemTask,
};
use mttx_testkit::{
    DpopKey, OidcIssuer, TestClock, TestServer, TestTenant, minimal_config, new_id, now,
    unique_email,
};
use serde_json::{Value, json};
use std::collections::BTreeSet;

const SECRET_EVENTS: &str = "kind:secret.version_created";
const FRAME_LIMIT: Duration = Duration::from_secs(10);

fn audit_path(tenant: &TenantId) -> String {
    format!("/api/v1/tenants/{tenant}/audit")
}

async fn list(server: &TestServer, tenant: &TestTenant, query: &str) -> Value {
    server
        .get_as(format!("{}{query}", audit_path(&tenant.id)), &tenant.token)
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json_value()
}

fn ids(page: &Value) -> Vec<String> {
    page["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|event| event["id"].as_str().unwrap().to_owned())
        .collect()
}

async fn create_secret(server: &TestServer, tenant: &TestTenant, name: &str) {
    server
        .post_as(
            format!("/api/v1/tenants/{}/secrets/{name}/versions", tenant.id),
            &tenant.token,
        )
        .json(json!({ "value": "hunter2" }))
        .send()
        .await
        .assert_status(StatusCode::CREATED);
}

/// The newest secret event's ID, which the stream tests resume after.
async fn newest_secret_event(server: &TestServer, tenant: &TestTenant) -> String {
    ids(&list(server, tenant, &format!("?q={SECRET_EVENTS}&limit=1")).await)[0].clone()
}

#[tokio::test]
async fn pages_walk_the_matching_events_newest_first_without_repeats() {
    let server = TestServer::new().await;
    let tenant = server.tenant().await;
    for name in ["alpha", "beta", "gamma"] {
        create_secret(&server, &tenant, name).await;
    }

    let first = list(&server, &tenant, &format!("?q={SECRET_EVENTS}&limit=2")).await;
    assert_eq!(first["items"].as_array().unwrap().len(), 2);
    let cursor = first["next_cursor"]
        .as_str()
        .expect("a next page")
        .to_owned();
    let second = list(
        &server,
        &tenant,
        &format!("?q={SECRET_EVENTS}&limit=2&cursor={cursor}"),
    )
    .await;

    let mut seen = ids(&first);
    seen.extend(ids(&second));
    assert_eq!(seen.len(), 3);
    assert_eq!(second["next_cursor"], Value::Null);
    let mut unique = seen.clone();
    unique.sort();
    unique.dedup();
    assert_eq!(unique.len(), 3);
    assert!(seen.windows(2).all(|pair| pair[0] > pair[1]));
}

#[tokio::test]
async fn reading_the_log_records_nothing() {
    let server = TestServer::new().await;
    let tenant = server.tenant().await;
    let count = || async {
        server
            .depot()
            .audit_list(&tenant.id, &AuditFilter::All, None, 500)
            .await
            .unwrap()
            .items
            .len()
    };
    list(&server, &tenant, "").await;
    let before = count().await;
    list(&server, &tenant, "").await;
    assert_eq!(count().await, before);
}

#[tokio::test]
async fn an_invalid_query_is_refused_with_where_it_stopped() {
    let server = TestServer::new().await;
    let tenant = server.tenant().await;

    let response = server
        .get_as(
            format!(
                "{}?q=kind:secret.version_created%20knd:x",
                audit_path(&tenant.id)
            ),
            &tenant.token,
        )
        .send()
        .await
        .assert_status(StatusCode::BAD_REQUEST);
    let problem = response.json_value();
    assert_eq!(problem["code"], "invalid-audit-query");
    assert_eq!(problem["query"]["suggestion"], "kind");
    assert!(problem["query"]["position"].as_u64().unwrap() > 0);
}

#[tokio::test]
async fn an_invalid_cursor_is_refused() {
    let server = TestServer::new().await;
    let tenant = server.tenant().await;
    let response = server
        .get_as(
            format!("{}?cursor=zz", audit_path(&tenant.id)),
            &tenant.token,
        )
        .send()
        .await
        .assert_status(StatusCode::BAD_REQUEST);
    assert_eq!(response.json_value()["code"], "invalid-cursor");
}

#[tokio::test]
async fn an_event_is_found_in_its_tenant_only() {
    let server = TestServer::new().await;
    let tenant = server.tenant().await;
    let other = server.tenant().await;
    create_secret(&server, &tenant, "alpha").await;
    let id = newest_secret_event(&server, &tenant).await;

    let event = server
        .get_as(format!("{}/{id}", audit_path(&tenant.id)), &tenant.token)
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json_value();
    assert_eq!(event["id"], id);
    assert_eq!(event["kind"], "secret.version_created");

    let elsewhere = server
        .get_as(format!("{}/{id}", audit_path(&other.id)), &other.token)
        .send()
        .await
        .assert_status(StatusCode::NOT_FOUND);
    assert_eq!(elsewhere.json_value()["code"], "audit-event-not-found");
}

#[tokio::test]
async fn a_caller_without_audit_read_is_refused_and_the_refusal_is_recorded() {
    let server = TestServer::new().await;
    let tenant = server.tenant().await;
    let member = unique_email("member");
    let mut value = serde_json::to_value(minimal_config(&tenant.id, &tenant.owner)).unwrap();
    value["tenant"]["access"].as_array_mut().unwrap().push(
        json!({ "provider": "mattrax", "email": member.as_str(), "role": "self-enrollment" }),
    );
    let config: ResolvedConfig = serde_json::from_value(value).unwrap();
    server.activate_config(&tenant.id, &config).await;
    let credential = server.session_for(&member).await;

    let response = server
        .get_as(audit_path(&tenant.id), &credential)
        .send()
        .await
        .assert_status(StatusCode::FORBIDDEN);
    assert_eq!(response.json_value()["code"], "insufficient-permission");

    let refusals = server
        .depot()
        .audit_list(&tenant.id, &AuditFilter::All, None, 500)
        .await
        .unwrap()
        .items
        .into_iter()
        .filter(|event| event.data.kind() == AuditKind::AuthAccessDenied)
        .count();
    assert_eq!(refusals, 1);
}

/// A server-sent event, decoded from its frame.
struct Frame {
    id: Option<String>,
    event: Option<String>,
    data: Value,
}

/// An open audit stream, read a frame at a time over a real connection.
struct Stream {
    response: reqwest::Response,
    buffer: String,
}

impl Stream {
    async fn connect(
        server: &TestServer,
        tenant: &TestTenant,
        query: &str,
        last_event_id: Option<&str>,
    ) -> Self {
        let path = format!("{}/stream", audit_path(&tenant.id));
        let proof = tenant.token.key.proof(
            "GET",
            &format!("{}{path}", server.base_url()),
            Some(&tenant.token.secret),
            now(),
        );
        Self::open(
            server,
            &path,
            query,
            last_event_id,
            &format!("DPoP {}", tenant.token.secret),
            Some(proof.as_str()),
        )
        .await
    }

    async fn connect_bearer(
        server: &TestServer,
        tenant: &TenantId,
        token: &str,
        query: &str,
    ) -> Self {
        let path = format!("{}/stream", audit_path(tenant));
        Self::open(server, &path, query, None, &format!("Bearer {token}"), None).await
    }

    async fn open(
        server: &TestServer,
        path: &str,
        query: &str,
        last_event_id: Option<&str>,
        authorization: &str,
        proof: Option<&str>,
    ) -> Self {
        mttx_api_backend::install_tls_provider();
        let mut request = reqwest::Client::new()
            .get(format!("{}{path}?{query}", server.base_url()))
            .header("authorization", authorization);
        if let Some(proof) = proof {
            request = request.header("dpop", proof);
        }
        if let Some(id) = last_event_id {
            request = request.header("last-event-id", id);
        }
        let response = request.send().await.unwrap();
        if response.status() != StatusCode::OK {
            let status = response.status();
            let body = response.text().await.unwrap_or_default();
            panic!("the stream was refused: {status} {body}");
        }
        Self {
            response,
            buffer: String::new(),
        }
    }

    /// The next frame, or `None` when the stream has ended.
    async fn next(&mut self) -> Option<Frame> {
        loop {
            if let Some(end) = self.buffer.find("\n\n") {
                let raw: String = self.buffer.drain(..end + 2).collect();
                if let Some(frame) = parse_frame(&raw) {
                    return Some(frame);
                }
                continue;
            }
            let chunk: Option<Bytes> = tokio::time::timeout(FRAME_LIMIT, self.response.chunk())
                .await
                .expect("a frame arrives")
                .unwrap();
            self.buffer.push_str(&String::from_utf8_lossy(&chunk?));
        }
    }
}

fn parse_frame(raw: &str) -> Option<Frame> {
    let mut frame = Frame {
        id: None,
        event: None,
        data: Value::Null,
    };
    let mut has_data = false;
    for line in raw.lines() {
        if let Some(value) = line.strip_prefix("id: ") {
            frame.id = Some(value.to_owned());
        } else if let Some(value) = line.strip_prefix("event: ") {
            frame.event = Some(value.to_owned());
        } else if let Some(value) = line.strip_prefix("data: ") {
            has_data = true;
            frame.data = serde_json::from_str(value).unwrap();
        }
    }
    has_data.then_some(frame)
}

#[tokio::test]
async fn a_stream_sends_an_event_committed_after_it_connects() {
    let server = TestServer::builder().listening().build().await;
    let tenant = server.tenant().await;
    let mut stream = Stream::connect(&server, &tenant, &format!("q={SECRET_EVENTS}"), None).await;

    create_secret(&server, &tenant, "after").await;
    server.polls.release().await;

    let frame = stream.next().await.expect("the event");
    assert_eq!(frame.id, Some(newest_secret_event(&server, &tenant).await));
    assert_eq!(frame.data["kind"], "secret.version_created");
}

#[tokio::test]
async fn a_stream_resumes_after_its_last_event_without_repeats() {
    let server = TestServer::builder().listening().build().await;
    let tenant = server.tenant().await;
    create_secret(&server, &tenant, "first").await;
    let resume_after = newest_secret_event(&server, &tenant).await;
    create_secret(&server, &tenant, "second").await;
    let second = newest_secret_event(&server, &tenant).await;

    let mut stream = Stream::connect(
        &server,
        &tenant,
        &format!("q={SECRET_EVENTS}"),
        Some(&resume_after),
    )
    .await;
    assert_eq!(
        stream.next().await.expect("the second event").id,
        Some(second.clone())
    );

    create_secret(&server, &tenant, "third").await;
    server.polls.release().await;
    let third = newest_secret_event(&server, &tenant).await;
    assert_eq!(
        stream.next().await.expect("the third event").id,
        Some(third)
    );
}

#[tokio::test]
async fn a_stream_ends_with_the_problem_once_its_session_is_signed_out() {
    let server = TestServer::builder().listening().build().await;
    let tenant = server.tenant().await;
    let mut stream = Stream::connect(&server, &tenant, &format!("q={SECRET_EVENTS}"), None).await;
    server.polls.release().await;
    server.polls.parked().await;

    server
        .delete_as("/api/v1/auth/session", &tenant.token)
        .send()
        .await
        .assert_status(StatusCode::NO_CONTENT);
    server.polls.release().await;

    let failure = stream.next().await.expect("the failure");
    assert_eq!(failure.event.as_deref(), Some("ruse/failure"));
    assert_eq!(failure.data["status"], 401);
    assert_eq!(failure.data["code"], "session-revoked");
    assert!(stream.next().await.is_none());
}

#[tokio::test]
async fn a_stream_refuses_an_invalid_query_before_it_starts() {
    let server = TestServer::new().await;
    let tenant = server.tenant().await;
    let response = server
        .get_as(
            format!("{}/stream?q=knd:x", audit_path(&tenant.id)),
            &tenant.token,
        )
        .send()
        .await
        .assert_status(StatusCode::BAD_REQUEST);
    assert_eq!(response.json_value()["code"], "invalid-audit-query");
}

const CI_SUBJECT: &str = "repo:acme/fleet:ref:refs/heads/main";

/// A tenant whose owner administers it, and whose token provider's `ci` subject may read the audit log
/// while `ci_access` is set.
fn ci_config(tenant: &TenantId, owner: &str, issuer: &str, ci_access: bool) -> ResolvedConfig {
    let mut access =
        vec![json!({ "provider": "mattrax", "email": owner, "role": "administrator" })];
    if ci_access {
        access.push(json!({ "provider": "github", "subject": CI_SUBJECT, "role": "ci" }));
    }
    serde_json::from_value(json!({
        "tenant": {
            "id": tenant.as_str(),
            "name": "Acme",
            "providers": [{ "id": "github", "name": "GitHub", "oidc": { "issuer": issuer } }],
            "roles": { "ci": ["audit:read"] },
            "access": access,
        },
    }))
    .expect("configuration")
}

/// A bearer token from `issuer` for the CI subject, issued at `iat` and expiring at `exp`.
fn bearer_token(issuer: &OidcIssuer, audience: &str, iat: i64, exp: i64) -> String {
    issuer.sign(&json!({
        "iss": issuer.issuer(),
        "aud": audience,
        "sub": CI_SUBJECT,
        "iat": iat,
        "exp": exp,
    }))
}

#[tokio::test]
async fn a_bearer_stream_ends_when_a_new_activation_removes_its_access() {
    let issuer = OidcIssuer::start().await;
    let server = TestServer::builder()
        .listening()
        .local_identity_providers()
        .build()
        .await;
    let tenant = server.tenant().await;
    server
        .activate_config(
            &tenant.id,
            &ci_config(&tenant.id, tenant.owner.as_str(), issuer.issuer(), true),
        )
        .await;
    let issued = now().unix_timestamp();
    let token = bearer_token(&issuer, server.base_url(), issued, issued + 300);
    let mut stream =
        Stream::connect_bearer(&server, &tenant.id, &token, &format!("q={SECRET_EVENTS}")).await;

    create_secret(&server, &tenant, "before-removal").await;
    server.polls.release().await;
    let first = stream.next().await.expect("the event");
    assert_eq!(first.data["kind"], "secret.version_created");

    server
        .activate_config(
            &tenant.id,
            &ci_config(&tenant.id, tenant.owner.as_str(), issuer.issuer(), false),
        )
        .await;
    server.polls.release().await;

    let failure = stream.next().await.expect("the failure");
    assert_eq!(failure.event.as_deref(), Some("ruse/failure"));
    assert_eq!(failure.data["status"], 403);
    assert_eq!(failure.data["code"], "not-allowed");
    assert!(stream.next().await.is_none());
}

#[tokio::test]
async fn a_bearer_stream_ends_at_the_tokens_expiry() {
    let clock = TestClock::start();
    let issuer = OidcIssuer::start_with_clock(clock.clone()).await;
    let server = TestServer::builder()
        .listening()
        .clock(clock.clone())
        .local_identity_providers()
        .build()
        .await;
    let tenant = server.tenant().await;
    server
        .activate_config(
            &tenant.id,
            &ci_config(&tenant.id, tenant.owner.as_str(), issuer.issuer(), true),
        )
        .await;
    let issued = clock.now().unix_timestamp();
    let token = bearer_token(&issuer, server.base_url(), issued, issued + 120);
    let mut stream =
        Stream::connect_bearer(&server, &tenant.id, &token, &format!("q={SECRET_EVENTS}")).await;

    create_secret(&server, &tenant, "before-expiry").await;
    clock.advance(119);
    server.polls.release().await;
    let before = stream.next().await.expect("the event before expiry");
    assert_eq!(before.data["kind"], "secret.version_created");

    clock.advance(1);
    server.polls.release().await;
    let failure = stream.next().await.expect("the failure at expiry");
    assert_eq!(failure.event.as_deref(), Some("ruse/failure"));
    assert_eq!(failure.data["status"], 401);
    assert_eq!(failure.data["code"], "token-expired");
    assert!(stream.next().await.is_none());
}

#[tokio::test]
async fn a_mattrax_token_stream_ends_at_the_tokens_expiry() {
    let clock = TestClock::start();
    let server = TestServer::builder()
        .listening()
        .fake_oidc()
        .clock(clock.clone())
        .build()
        .await;
    let tenant = server.tenant().await;
    let key = DpopKey::generate();
    let audience = server.server_key_id().await;
    let id_token = server.mattrax_idp().id_token(
        &audience,
        tenant.owner.as_str(),
        tenant.owner.as_str(),
        &key.thumbprint(),
    );
    let path = format!("{}/stream", audit_path(&tenant.id));
    let proof = key.proof(
        "GET",
        &format!("{}{path}", server.base_url()),
        Some(&id_token),
        now(),
    );
    let mut stream = Stream::open(
        &server,
        &path,
        &format!("q={SECRET_EVENTS}"),
        None,
        &format!("DPoP {id_token}"),
        Some(proof.as_str()),
    )
    .await;

    create_secret(&server, &tenant, "before-expiry").await;
    clock.advance(299);
    server.polls.release().await;
    let before = stream.next().await.expect("the event before expiry");
    assert_eq!(before.data["kind"], "secret.version_created");

    clock.advance(1);
    server.polls.release().await;
    let failure = stream.next().await.expect("the failure at expiry");
    assert_eq!(failure.event.as_deref(), Some("ruse/failure"));
    assert_eq!(failure.data["status"], 401);
    assert_eq!(failure.data["code"], "token-expired");
    assert!(stream.next().await.is_none());
}

#[tokio::test]
async fn a_burst_at_one_time_is_streamed_exactly_once_each() {
    const BURST: usize = 4200;
    let clock = TestClock::start();
    let server = TestServer::builder()
        .listening()
        .clock(clock.clone())
        .build()
        .await;
    let tenant = server.tenant().await;
    let at = clock.now();
    let event = || {
        AuditEvent::new(
            new_id::<AuditEventId>(),
            tenant.id.clone(),
            at,
            AuditActor::System {
                task: SystemTask::Sweep,
            },
            None,
            Outcome::Success,
            AuditData::TenantDeleted {},
        )
    };
    let mut created = BTreeSet::new();
    for _ in 0..BURST {
        let event = event();
        created.insert(event.id.to_string());
        server.depot().audit_append(&event).await.unwrap();
    }
    let mut stream = Stream::connect(&server, &tenant, "q=kind:tenant.deleted", None).await;

    let mut seen = BTreeSet::new();
    for _ in 0..BURST {
        let id = stream.next().await.expect("an event").id.expect("an id");
        assert!(seen.insert(id.clone()), "{id} was delivered twice");
    }
    assert_eq!(seen, created);

    let late = event();
    let late_id = late.id.to_string();
    server.depot().audit_append(&late).await.unwrap();
    server.polls.release().await;
    let frame = stream.next().await.expect("the late event");
    assert_eq!(frame.id, Some(late_id));
}
