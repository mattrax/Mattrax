use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use bytes::Bytes;
use http::{HeaderMap, Request, Response, StatusCode};
use http_body_util::Full;
use mttx_api::Registration;
use mttx_api_backend::auth_ui;
use mttx_api_backend::crypto::SecretCrypto;
use mttx_api_backend::enrollment;
use mttx_api_backend::mail::{MailError, Mailer};
use mttx_api_backend::sso;
use mttx_api_backend::state::ApiState;
use mttx_api_backend::{oauth, router as api_router};
use mttx_depot::Depot;
use mttx_depot_sqlite::SqliteDepot;
use mttx_domain::{Email, Timestamp};
use mttx_storage::Storage;
use mttx_storage_fs::FsStorage;
use ruse::{Body, Router};
use sha2::{Digest as _, Sha256};

struct CaptureMailer(Arc<Mutex<Option<String>>>);

#[async_trait]
impl Mailer for CaptureMailer {
    async fn send_code(&self, _to: &Email, code: &str) -> Result<(), MailError> {
        *self.0.lock().unwrap() = Some(code.to_owned());
        Ok(())
    }
}

fn temp_dir() -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "mattrax-oauth-test-{}-{}",
        std::process::id(),
        Timestamp::now().unix_timestamp()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

async fn setup() -> (Arc<ApiState>, Router, Arc<Mutex<Option<String>>>) {
    let dir = temp_dir();
    let storage: Arc<dyn Storage> =
        Arc::new(FsStorage::from_url(&format!("fs://{}", dir.join("storage").display())).unwrap());
    let depot: Arc<dyn Depot> = Arc::new(SqliteDepot::connect("sqlite::memory:").await.unwrap());
    let code = Arc::new(Mutex::new(None));
    let mailer: Arc<dyn Mailer> = Arc::new(CaptureMailer(Arc::clone(&code)));
    let state = ApiState::new(
        storage,
        depot,
        SecretCrypto::new([3u8; 32]),
        Some(mailer),
        Some("http://mattrax.test".to_owned()),
        None,
        Registration::Open,
    );
    let router = Router::new()
        .group(auth_ui::auth_ui(Arc::clone(&state)))
        .group(enrollment::enrollment(Arc::clone(&state)))
        .group(sso::sso(Arc::clone(&state)))
        .group(oauth::oauth(Arc::clone(&state)))
        .nest("/api/v1", api_router(Arc::clone(&state)));
    (state, router, code)
}

async fn send(
    router: &Router,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: Option<String>,
) -> (StatusCode, HeaderMap, String) {
    let mut builder = Request::builder()
        .method(method)
        .uri(format!("http://mattrax.test{path}"));
    for (name, value) in headers {
        builder = builder.header(*name, *value);
    }
    let request = builder
        .body(Full::new(Bytes::from(body.unwrap_or_default())))
        .unwrap();
    let response: Response<Body> = router.handle(request).await;
    let status = response.status();
    let headers = response.headers().clone();
    let body = response.into_body().collect().await.unwrap();
    (status, headers, String::from_utf8_lossy(&body).into_owned())
}

fn header<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers.get(name).and_then(|value| value.to_str().ok())
}

fn cookie_pair(set_cookie: &str) -> Option<String> {
    set_cookie
        .split(';')
        .next()
        .map(str::trim)
        .filter(|pair| pair.contains('='))
        .map(str::to_owned)
}

fn pkce(verifier: &str) -> String {
    let digest = Sha256::digest(verifier.as_bytes());
    base64::Engine::encode(&base64::engine::general_purpose::URL_SAFE_NO_PAD, digest)
}

async fn sign_in_email(
    router: &Router,
    code_slot: &Arc<Mutex<Option<String>>>,
    email: &str,
) -> (String, String) {
    let (status, headers, body) = send(router, "GET", "/auth/session", &[], None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let csrf_set = headers
        .get_all(http::header::SET_COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .find_map(cookie_pair)
        .expect("csrf cookie");
    let csrf_cookie = csrf_set.split_once('=').unwrap().1.to_owned();
    let value: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(value["csrf_token"], csrf_cookie);
    let cookie_header = format!("mttx_csrf={csrf_cookie}");
    let (status, _, body) = send(
        router,
        "POST",
        "/auth/email/start",
        &[
            ("content-type", "application/json"),
            ("cookie", &cookie_header),
            ("x-csrf-token", &csrf_cookie),
        ],
        Some(format!("{{\"email\":\"{email}\"}}")),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    let start: serde_json::Value = serde_json::from_str(&body).unwrap();
    let login_id = start["login_id"].as_str().unwrap().to_owned();
    let code = loop {
        if let Some(code) = code_slot.lock().unwrap().clone() {
            break code;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    };
    let (status, headers, body) = send(
        router,
        "POST",
        "/auth/email/verify",
        &[
            ("content-type", "application/json"),
            ("cookie", &cookie_header),
            ("x-csrf-token", &csrf_cookie),
        ],
        Some(format!(
            "{{\"login_id\":\"{login_id}\",\"code\":\"{code}\"}}"
        )),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let session_set = headers
        .get_all(http::header::SET_COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .find(|value| value.starts_with("mttx_session="))
        .and_then(cookie_pair)
        .expect("session cookie");
    (format!("{cookie_header}; {session_set}"), csrf_cookie)
}

#[tokio::test]
async fn oauth_authorization_code_refresh_revoke_and_device_flow() {
    let (_state, router, code_slot) = setup().await;

    let (status, _, body) = send(
        &router,
        "GET",
        "/.well-known/oauth-authorization-server",
        &[],
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let metadata: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(
        metadata["code_challenge_methods_supported"],
        serde_json::json!(["S256"])
    );
    assert_eq!(metadata["client_id_metadata_document_supported"], true);
    assert!(
        metadata["scopes_supported"]
            .as_array()
            .unwrap()
            .iter()
            .any(|scope| scope == "deployments:approve")
    );

    let (status, _, body) = send(
        &router,
        "POST",
        "/oauth/register",
        &[("content-type", "application/json")],
        Some(
            serde_json::json!({
                "client_name": "Third party",
                "redirect_uris": ["http://127.0.0.1:4321/callback"]
            })
            .to_string(),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let client: serde_json::Value = serde_json::from_str(&body).unwrap();
    let client_id = client["client_id"].as_str().unwrap().to_owned();

    let (cookie, csrf) = sign_in_email(&router, &code_slot, "alice@example.com").await;

    let verifier = "a-very-long-pkce-verifier-for-the-oauth-test-123456";
    let challenge = pkce(verifier);
    let redirect_uri = "http://127.0.0.1:4321/callback";
    let scope = "account:read deployments:read offline_access";
    let authorize_path = format!(
        "/oauth/authorize?response_type=code&client_id={client_id}&redirect_uri={}&scope={}&state=xyz&code_challenge={challenge}&code_challenge_method=S256",
        "http%3A%2F%2F127.0.0.1%3A4321%2Fcallback",
        scope.replace(' ', "%20"),
    );
    let (status, headers, body) = send(&router, "GET", &authorize_path, &[], None).await;
    assert_eq!(status, StatusCode::FOUND, "{body}");
    let location = header(&headers, "location").unwrap();
    let request_id = location
        .split("request=")
        .nth(1)
        .unwrap()
        .split('&')
        .next()
        .unwrap()
        .to_owned();

    let (status, _, body) = send(
        &router,
        "GET",
        &format!("/auth/requests/{request_id}"),
        &[("cookie", &cookie)],
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let context: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(context["client_name"], "Third party");
    assert_eq!(context["signed_in"]["email"], "alice@example.com");
    assert_eq!(context["redirect_origin"], "http://127.0.0.1:4321");

    let (status, _, body) = send(
        &router,
        "POST",
        &format!("/auth/requests/{request_id}"),
        &[
            ("content-type", "application/json"),
            ("cookie", &cookie),
            ("x-csrf-token", &csrf),
        ],
        Some("{\"decision\":\"approve\"}".to_owned()),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let decision: serde_json::Value = serde_json::from_str(&body).unwrap();
    let redirect_to = decision["redirect_to"].as_str().unwrap();
    assert!(redirect_to.starts_with(redirect_uri));
    let code = redirect_to
        .split("code=")
        .nth(1)
        .unwrap()
        .split('&')
        .next()
        .unwrap()
        .to_owned();

    // Wrong verifier fails.
    let (status, _, _) = send(
        &router,
        "POST",
        "/oauth/token",
        &[("content-type", "application/x-www-form-urlencoded")],
        Some(format!(
            "grant_type=authorization_code&code={code}&redirect_uri={}&client_id={client_id}&code_verifier=wrong",
            "http%3A%2F%2F127.0.0.1%3A4321%2Fcallback"
        )),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    let token_body = format!(
        "grant_type=authorization_code&code={code}&redirect_uri={}&client_id={client_id}&code_verifier={verifier}",
        "http%3A%2F%2F127.0.0.1%3A4321%2Fcallback"
    );
    let (status, headers, body) = send(
        &router,
        "POST",
        "/oauth/token",
        &[("content-type", "application/x-www-form-urlencoded")],
        Some(token_body.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(header(&headers, "cache-control"), Some("no-store"));
    let tokens: serde_json::Value = serde_json::from_str(&body).unwrap();
    let access_token = tokens["access_token"].as_str().unwrap().to_owned();
    let refresh_token = tokens["refresh_token"].as_str().unwrap().to_owned();

    let (status, _, body) = send(
        &router,
        "GET",
        "/auth/requests/nope",
        &[("cookie", &cookie)],
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");

    let (status, _, body) = send(
        &router,
        "GET",
        "/api/v1/me",
        &[("authorization", &format!("Bearer {access_token}"))],
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let me: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(me["account"]["email"], "alice@example.com");
    assert_eq!(me["client_id"], client_id);
    assert_eq!(me["token"]["kind"], "access");
    let (status, headers, _) = send(
        &router,
        "GET",
        "/api/v1/tenants",
        &[("authorization", &format!("Bearer {access_token}"))],
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert!(
        header(&headers, "www-authenticate")
            .unwrap()
            .contains("Bearer")
    );

    let (status, _, body) = send(
        &router,
        "POST",
        "/oauth/token",
        &[("content-type", "application/x-www-form-urlencoded")],
        Some(format!(
            "grant_type=refresh_token&refresh_token={refresh_token}&client_id={client_id}"
        )),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let refreshed: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_ne!(refreshed["access_token"], tokens["access_token"]);
    let new_refresh = refreshed["refresh_token"].as_str().unwrap().to_owned();

    // Old refresh token reuse revokes the session.
    let (status, _, body) = send(
        &router,
        "POST",
        "/oauth/token",
        &[("content-type", "application/x-www-form-urlencoded")],
        Some(format!(
            "grant_type=refresh_token&refresh_token={refresh_token}&client_id={client_id}"
        )),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(body.contains("invalid_grant"));

    // Code replay fails.
    let (status, _, _) = send(
        &router,
        "POST",
        "/oauth/token",
        &[("content-type", "application/x-www-form-urlencoded")],
        Some(token_body),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // Device flow.
    let (status, _, body) = send(
        &router,
        "POST",
        "/oauth/device_authorization",
        &[("content-type", "application/x-www-form-urlencoded")],
        Some("client_id=mttx-cli&scope=account%3Aread+offline_access".to_owned()),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let device: serde_json::Value = serde_json::from_str(&body).unwrap();
    let device_code = device["device_code"].as_str().unwrap().to_owned();
    let user_code = device["user_code"].as_str().unwrap().to_owned();

    let (status, _, body) = send(
        &router,
        "POST",
        "/oauth/token",
        &[("content-type", "application/x-www-form-urlencoded")],
        Some(format!(
            "grant_type=urn%3Aietf%3Aparams%3Aoauth%3Agrant-type%3Adevice_code&device_code={device_code}&client_id=mttx-cli"
        )),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(body.contains("authorization_pending"), "{body}");

    let (status, _, body) = send(
        &router,
        "GET",
        &format!("/auth/requests/{user_code}"),
        &[("cookie", &cookie)],
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let device_context: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(device_context["kind"], "device");
    let device_request_id = device_context["id"].as_str().unwrap().to_owned();
    let (status, _, body) = send(
        &router,
        "POST",
        &format!("/auth/requests/{device_request_id}"),
        &[
            ("content-type", "application/json"),
            ("cookie", &cookie),
            ("x-csrf-token", &csrf),
        ],
        Some("{\"decision\":\"approve\"}".to_owned()),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let device_token_form = format!(
        "grant_type=urn%3Aietf%3Aparams%3Aoauth%3Agrant-type%3Adevice_code&device_code={device_code}&client_id=mttx-cli"
    );
    let (status, _, body) = send(
        &router,
        "POST",
        "/oauth/token",
        &[("content-type", "application/x-www-form-urlencoded")],
        Some(device_token_form),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let device_tokens: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert!(device_tokens["access_token"].is_string());
    let _ = (access_token, new_refresh);
}
