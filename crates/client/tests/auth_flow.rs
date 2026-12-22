#![allow(
    clippy::unwrap_used,
    clippy::disallowed_types,
    reason = "tests fail loudly when their setup is wrong; the scripted server keeps its requests in memory"
)]

//! The client's sign-in and credential behaviour, against a scripted server
//! that records every request.

mod support;

use std::sync::{Arc, Mutex};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use http::{HeaderMap, StatusCode};
use mttx_api::{Issue, Problem};
use mttx_client::{
    ApiError, ApproveDeploymentError, Client, Context, Credentials, DpopKey, StoredCredential,
    StoredKey, auth, signin,
};
use mttx_domain::{Clock, SystemClock, TenantId};
use mttx_egress::{Egress, Policy, Request, Response, SendFuture};
use support::{FixedEntropy, MemoryFiles, clock_at};

const SERVER: &str = "https://mdm.example";
const CREDENTIALS: &str = "/virtual/mattrax/credentials.json";

/// What the scripted server saw of one request.
#[derive(Clone, Debug)]
struct Seen {
    method: String,
    url: String,
    authorization: Option<String>,
    dpop: Option<String>,
    body: String,
}

type Handler = Box<dyn Fn(&Seen) -> (u16, String) + Send + Sync>;

/// Answers each request from the script and records it.
struct Scripted {
    handler: Handler,
    seen: Arc<Mutex<Vec<Seen>>>,
}

impl Egress for Scripted {
    fn send(&self, _policy: Policy, request: Request) -> SendFuture<'_> {
        let header = |name: &str| {
            request
                .headers
                .get(name)
                .and_then(|value| value.to_str().ok())
                .map(str::to_owned)
        };
        let seen = Seen {
            method: request.method.to_string(),
            url: request.url.to_string(),
            authorization: header("authorization"),
            dpop: header("dpop"),
            body: String::from_utf8_lossy(&request.body).into_owned(),
        };
        self.seen.lock().unwrap().push(seen.clone());
        let (status, body) = (self.handler)(&seen);
        Box::pin(async move {
            Ok(Response {
                status: StatusCode::from_u16(status).unwrap(),
                headers: HeaderMap::new(),
                body: body.into_bytes().into(),
            })
        })
    }
}

struct World {
    context: Context,
    files: Arc<MemoryFiles>,
    seen: Arc<Mutex<Vec<Seen>>>,
}

fn world(
    clock: Arc<dyn Clock>,
    handler: impl Fn(&Seen) -> (u16, String) + Send + Sync + 'static,
) -> World {
    let files = Arc::new(MemoryFiles::new(clock.clone()));
    let seen = Arc::new(Mutex::new(Vec::new()));
    let context = Context {
        clock,
        entropy: Arc::new(FixedEntropy(9)),
        egress: Arc::new(Scripted {
            handler: Box::new(handler),
            seen: seen.clone(),
        }),
        files: files.clone(),
        credentials_path: CREDENTIALS.into(),
        oidc_token: None,
        github_oidc: None,
    };
    World {
        context,
        files,
        seen,
    }
}

fn stored(token: &str, email: &str) -> StoredCredential {
    let key = DpopKey::generate(&FixedEntropy(9)).unwrap();
    StoredCredential {
        email: Some(email.to_owned()),
        provider: "oidc:https://idp.example#mdm".to_owned(),
        subject: "subject-1".to_owned(),
        token: token.to_owned(),
        key: StoredKey::from_key(&key),
    }
}

fn save_credentials(context: &Context, credential: StoredCredential) {
    let mut credentials = Credentials::default();
    credentials.insert(SERVER, credential);
    credentials.save(context).unwrap();
}

fn stored_credentials(files: &MemoryFiles) -> Credentials {
    let bytes = files.contents(std::path::Path::new(CREDENTIALS)).unwrap();
    serde_json::from_slice(&bytes).unwrap()
}

const SESSION: &str = r#"{"provider":"oidc:https://idp.example#mdm","subject":"subject-1","email":"ada@example.com","claims_checked_at":"2026-12-23T00:00:00Z","via_server":false,"server_provider":"oidc","can_create_tenants":false}"#;

const SESSION_EXPIRED: &str = r#"{"type":"about:blank#session-expired","title":"Unauthorized","status":401,"detail":"expired","code":"session-expired"}"#;

/// The JSON payload of a DPoP proof.
fn proof_payload(proof: &str) -> serde_json::Value {
    let part = proof.split('.').nth(1).unwrap();
    serde_json::from_slice(&URL_SAFE_NO_PAD.decode(part).unwrap()).unwrap()
}

/// The x coordinate of the key a DPoP proof is signed with, from its header.
fn proof_key(proof: &str) -> String {
    let part = proof.split('.').next().unwrap();
    let header: serde_json::Value =
        serde_json::from_slice(&URL_SAFE_NO_PAD.decode(part).unwrap()).unwrap();
    header["jwk"]["x"].as_str().unwrap().to_owned()
}

fn session_only(seen: &Seen) -> (u16, String) {
    if seen.url.ends_with("/auth/session") {
        return (200, SESSION.to_owned());
    }
    (500, "unexpected".to_owned())
}

#[tokio::test]
async fn an_oidc_token_from_the_environment_takes_precedence_over_the_stored_session() {
    let world = world(clock_at(1_000_000), session_only);
    save_credentials(&world.context, stored("session-token", "ada@example.com"));
    let context = Context {
        oidc_token: Some("oidc-jwt".to_owned()),
        ..world.context.clone()
    };

    Client::new(SERVER, context)
        .unwrap()
        .session()
        .await
        .unwrap();

    let seen = world.seen.lock().unwrap();
    assert_eq!(seen[0].authorization.as_deref(), Some("Bearer oidc-jwt"));
    assert!(
        seen[0].dpop.is_none(),
        "a bearer request carries no DPoP proof"
    );
}

#[tokio::test]
async fn a_github_actions_token_is_requested_for_this_server_when_no_oidc_token_is_set() {
    let world = world(clock_at(1_000_000), |seen| {
        if seen.url.starts_with("https://actions.example/token") {
            return (200, r#"{"value":"gh-jwt"}"#.to_owned());
        }
        session_only(seen)
    });
    save_credentials(&world.context, stored("session-token", "ada@example.com"));
    let context = Context {
        github_oidc: Some(mttx_client::GithubOidc {
            request_url: "https://actions.example/token?api-version=2".to_owned(),
            request_token: "runner-token".to_owned(),
        }),
        ..world.context.clone()
    };

    Client::new(SERVER, context)
        .unwrap()
        .session()
        .await
        .unwrap();

    let seen = world.seen.lock().unwrap();
    assert!(
        seen[0].url.contains("audience=https%3A%2F%2Fmdm.example"),
        "{}",
        seen[0].url
    );
    assert_eq!(seen[1].authorization.as_deref(), Some("Bearer gh-jwt"));
}

#[tokio::test]
async fn the_stored_session_is_sent_with_a_proof_bound_to_the_request() {
    let world = world(clock_at(1_000_000), session_only);
    save_credentials(&world.context, stored("session-token", "ada@example.com"));

    Client::new(SERVER, world.context.clone())
        .unwrap()
        .session()
        .await
        .unwrap();

    let seen = world.seen.lock().unwrap();
    assert_eq!(seen[0].authorization.as_deref(), Some("DPoP session-token"));
    let payload = proof_payload(seen[0].dpop.as_deref().unwrap());
    assert_eq!(payload["htm"], "GET");
    assert_eq!(payload["htu"], "https://mdm.example/auth/session");
    assert!(
        payload["ath"].is_string(),
        "the proof binds the access token"
    );
}

#[tokio::test]
async fn with_no_credential_the_client_says_to_sign_in() {
    let world = world(clock_at(1_000_000), |_| (500, "no network".to_owned()));

    let error = Client::new(SERVER, world.context.clone())
        .unwrap()
        .session()
        .await
        .unwrap_err();

    assert!(error.to_string().contains("mttx auth login"), "{error}");
}

#[tokio::test]
async fn storing_a_new_sign_in_signs_the_previous_session_out_first() {
    let world = world(clock_at(1_000_000), |_| (204, String::new()));
    save_credentials(&world.context, stored("old-token", "old@example.com"));

    let outcome = auth::store_sign_in(
        &world.context,
        SERVER,
        stored("new-token", "new@example.com"),
    )
    .await
    .unwrap();

    assert!(outcome.replaced);
    assert!(outcome.previous_sign_out_error.is_none());
    let seen = world.seen.lock().unwrap();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].method, "DELETE");
    assert_eq!(seen[0].authorization.as_deref(), Some("DPoP old-token"));
    assert_eq!(
        stored_credentials(&world.files).get(SERVER).unwrap().token,
        "new-token"
    );
}

#[tokio::test]
async fn a_failed_sign_out_of_the_previous_session_still_replaces_it() {
    let world = world(clock_at(1_000_000), |_| (500, "down".to_owned()));
    save_credentials(&world.context, stored("old-token", "old@example.com"));

    let outcome = auth::store_sign_in(
        &world.context,
        SERVER,
        stored("new-token", "new@example.com"),
    )
    .await
    .unwrap();

    assert!(outcome.previous_sign_out_error.is_some());
    assert_eq!(
        stored_credentials(&world.files).get(SERVER).unwrap().token,
        "new-token"
    );
}

#[tokio::test]
async fn signing_out_removes_the_record_even_when_the_server_refuses() {
    let world = world(clock_at(1_000_000), |_| (401, SESSION_EXPIRED.to_owned()));
    save_credentials(&world.context, stored("session-token", "ada@example.com"));

    let outcome = auth::sign_out(&world.context, SERVER).await.unwrap();

    assert!(outcome.was_signed_in);
    assert!(outcome.logout_error.as_ref().unwrap().is_session_expired());
    assert!(stored_credentials(&world.files).get(SERVER).is_none());
}

#[tokio::test]
async fn a_session_the_server_has_expired_is_recognised_for_re_signing_in() {
    let world = world(clock_at(1_000_000), |_| (401, SESSION_EXPIRED.to_owned()));
    save_credentials(&world.context, stored("session-token", "ada@example.com"));

    let error = Client::new(SERVER, world.context.clone())
        .unwrap()
        .session()
        .await
        .unwrap_err();

    assert!(error.is_session_expired());
}

#[tokio::test]
async fn a_device_sign_in_polls_until_granted_and_binds_the_session_to_its_key() {
    let polls = Arc::new(Mutex::new(0_u32));
    let counter = polls.clone();
    let world = world(Arc::new(SystemClock), move |seen| {
        if seen.url.ends_with("/oauth/device_authorization") {
            return (
                200,
                r#"{"device_code":"dc-1","user_code":"ABCD-1234","verification_uri_complete":"https://mdm.example/auth/approvals/a1","expires_in":600,"interval":1}"#
                    .to_owned(),
            );
        }
        if seen.url.ends_with("/oauth/token") {
            let mut polls = counter.lock().unwrap();
            *polls += 1;
            if *polls == 1 {
                return (400, r#"{"error":"authorization_pending"}"#.to_owned());
            }
            return (
                200,
                r#"{"access_token":"granted-token","token_type":"DPoP"}"#.to_owned(),
            );
        }
        session_only(seen)
    });

    let tenant = TenantId::parse("tnt_01J0000000000000000000000Z").unwrap();
    let announced = Mutex::new(String::new());
    let credential = signin::sign_in(&world.context, SERVER, Some(&tenant), |authorization| {
        *announced.lock().unwrap() = authorization.user_code.clone();
    })
    .await
    .unwrap();

    assert_eq!(*announced.lock().unwrap(), "ABCD-1234");
    assert_eq!(credential.token, "granted-token");
    assert_eq!(credential.email.as_deref(), Some("ada@example.com"));
    let seen = world.seen.lock().unwrap();
    let authorization = seen
        .iter()
        .find(|s| s.url.ends_with("/device_authorization"))
        .unwrap();
    assert!(
        authorization
            .body
            .contains(&format!("\"tenant\":\"{tenant}\"")),
        "{}",
        authorization.body
    );
    let token_requests: Vec<_> = seen
        .iter()
        .filter(|s| s.url.ends_with("/oauth/token"))
        .collect();
    assert_eq!(token_requests.len(), 2, "one pending poll, then the grant");
    let session = seen
        .iter()
        .find(|s| s.url.ends_with("/auth/session"))
        .unwrap();
    assert_eq!(session.authorization.as_deref(), Some("DPoP granted-token"));
    assert_eq!(
        proof_key(token_requests[0].dpop.as_deref().unwrap()),
        proof_key(session.dpop.as_deref().unwrap()),
        "the poll and the session use one key"
    );
}

#[tokio::test]
async fn an_expired_device_code_says_so() {
    let world = world(Arc::new(SystemClock), |seen| {
        if seen.url.ends_with("/oauth/device_authorization") {
            return (
                200,
                r#"{"device_code":"dc-1","user_code":"ABCD-1234","verification_uri_complete":"https://mdm.example/x","expires_in":600,"interval":1}"#
                    .to_owned(),
            );
        }
        (400, r#"{"error":"expired_token"}"#.to_owned())
    });

    let error = signin::sign_in(&world.context, SERVER, None, |_| {})
        .await
        .unwrap_err();

    assert!(error.to_string().contains("expired"), "{error}");
}

#[tokio::test]
async fn a_poll_past_its_deadline_times_out_after_one_poll() {
    let world = world(Arc::new(SystemClock), |seen| {
        if seen.url.ends_with("/oauth/device_authorization") {
            return (
                200,
                r#"{"device_code":"dc-1","user_code":"ABCD-1234","verification_uri_complete":"https://mdm.example/x","expires_in":0,"interval":1}"#
                    .to_owned(),
            );
        }
        (400, r#"{"error":"authorization_pending"}"#.to_owned())
    });

    let error = signin::sign_in(&world.context, SERVER, None, |_| {})
        .await
        .unwrap_err();

    assert!(error.to_string().contains("expired"), "{error}");
    let polls = world
        .seen
        .lock()
        .unwrap()
        .iter()
        .filter(|s| s.url.ends_with("/oauth/token"))
        .count();
    assert_eq!(polls, 1);
}

#[test]
fn an_approval_refused_for_unacknowledged_warnings_says_which_warnings() {
    let problem = Problem::new(StatusCode::CONFLICT, "unacknowledged-warnings", "warnings")
        .with_issues(vec![Issue {
            code: "stale-base".to_owned(),
            pointer: String::new(),
            message: "built on an old version".to_owned(),
        }]);
    let error = mttx_client::Error::Api(Box::new(ApiError {
        status: StatusCode::CONFLICT,
        problem,
    }));

    match ApproveDeploymentError::from_error(error) {
        ApproveDeploymentError::UnacknowledgedWarnings(issues) => {
            assert_eq!(issues[0].code, "stale-base");
        }
        other => panic!("expected unacknowledged warnings, got {other:?}"),
    }
}

#[test]
fn a_code_from_a_newer_server_is_a_plain_failure() {
    let problem = Problem::new(StatusCode::CONFLICT, "a-new-code", "new");
    let error = mttx_client::Error::Api(Box::new(ApiError {
        status: StatusCode::CONFLICT,
        problem,
    }));
    assert!(matches!(
        ApproveDeploymentError::from_error(error),
        ApproveDeploymentError::Failed(_)
    ));
}
