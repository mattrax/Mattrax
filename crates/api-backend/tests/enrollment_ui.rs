#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::disallowed_macros,
    reason = "test code reads the wall clock and OS randomness"
)]
#![allow(clippy::unwrap_used)]

mod common;

use android_dm_policy::ManagementMode;
use android_dm_protocol::envelope;
use android_dm_protocol::{EnrollmentCompleteRequest, EnrollmentStartRequest};
use bytes::Bytes;
use http::{Method, StatusCode};
use mttx_api::Registration;
use mttx_api_backend::enrollment;
use mttx_api_backend::management::handle_request;
use mttx_config_schema::{OidcConfig, SsoConfig, SsoProtocol, SsoProvider, Text};
use mttx_depot::{NewEnrollmentToken, NewSession};
use mttx_domain::{Email, SessionId, SessionKind, SessionPrincipal, TenantId};
use mttx_testkit::DeviceKey;
use serde_json::{Value, json};
use url::Url;

use common::*;

fn start_request(
    key: &DeviceKey,
    mode: ManagementMode,
    pkce_challenge: String,
    state: String,
    token: Option<String>,
    email: Option<Email>,
) -> EnrollmentStartRequest {
    let transcript = envelope::enrollment_start_transcript(
        mode,
        &key.spki_b64,
        &pkce_challenge,
        &state,
        token.as_deref(),
        email.as_ref().map(|email| email.as_str()),
    );
    EnrollmentStartRequest {
        mode,
        device_public_key_spki_b64: key.spki_b64.clone(),
        proof: key.sign(&transcript),
        pkce_challenge,
        state,
        token,
        email,
    }
}

async fn mdm_call(
    app: &TestApp,
    path: &str,
    body: &impl serde::Serialize,
) -> (StatusCode, Vec<u8>) {
    let bytes = Bytes::from(serde_json::to_vec(body).unwrap());
    let mut headers = http::HeaderMap::new();
    headers.insert(
        http::header::CONTENT_TYPE,
        "application/json".parse().unwrap(),
    );
    let uri: http::Uri = format!("https://mdm.test{path}").parse().unwrap();
    let response = handle_request(&app.state, &Method::POST, &uri, &headers, bytes).await;
    let status = response.status();
    let body = http_body_util::BodyExt::collect(response.into_body())
        .await
        .unwrap()
        .to_bytes()
        .to_vec();
    (status, body)
}

async fn start_email_enrollment(
    app: &TestApp,
    email: &str,
    verifier: &str,
) -> (String, String, DeviceKey) {
    let key = DeviceKey::generate();
    let pin = key.pin.clone();
    let start = start_request(
        &key,
        ManagementMode::WorkProfile,
        pkce(verifier),
        "enroll-state".to_owned(),
        None,
        Some(Email::parse(email).unwrap()),
    );
    let (status, body) = mdm_call(app, "/mdm/v1/enroll/sessions", &start).await;
    assert_eq!(status, StatusCode::CREATED, "{}", body_text(&body));
    let response: Value = serde_json::from_slice(&body).unwrap();
    let session = response["session_id"].as_str().unwrap().to_owned();
    assert_eq!(
        response["authorization_url"],
        format!(
            "http://mattrax.test/enroll/{session}?login_hint={}",
            mttx_domain::percent_encode(email)
        )
    );
    assert!(response["code"].is_null());
    (session, pin, key)
}

#[tokio::test]
async fn enrollment_approval_ui_authenticates_authorizes_and_completes() {
    let app = setup(Registration::Disabled, None, true, fixed_time()).await;
    let owner = Email::parse("owner@acme.example").unwrap();
    let tenant = mttx_testkit::new_id::<TenantId>();
    app.state
        .depot
        .tenant_create(
            mttx_depot::NewTenant {
                id: tenant.clone(),
                name: "Acme".to_owned(),
                created_at: fixed_time(),
            },
            &owner,
        )
        .await
        .unwrap();
    app.state
        .depot
        .tenant_domain_set(&tenant, Some("acme.example"))
        .await
        .unwrap();

    let (cookie, csrf) = sign_in_email(&app, "owner@acme.example").await;
    let verifier = "enrollment-ui-pkce-verifier-long-enough";
    let (session, pin, key) = start_email_enrollment(&app, "alice@acme.example", verifier).await;
    let context_path = format!("/enroll/{session}/context");
    let decide_path = format!("/enroll/{session}");

    let (status, _, body) = get(&app, &context_path).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
    assert_eq!(json(&body)["code"], "not-signed-in");

    let (status, _, body) = get_headers(&app, &context_path, &[("cookie", &cookie)]).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let context = json(&body);
    assert_eq!(context["tenant_id"], tenant.as_str());
    assert_eq!(context["tenant_name"], "Acme");
    assert_eq!(context["platform"], "android");
    assert_eq!(context["mode"], "work_profile");
    assert_eq!(context["key_fingerprint"], pin);
    assert_eq!(
        context["expires_at"],
        fixed_time().add_minutes(15).to_string()
    );
    assert_eq!(context["signed_in"]["email"], "owner@acme.example");
    assert_eq!(context["assigned_user_email"], Value::Null);
    assert_eq!(context["requested_email"], "alice@acme.example");

    let (status, _, body) =
        get_headers(&app, "/enroll/ens_missing/context", &[("cookie", &cookie)]).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(json(&body)["code"], "session-not-found");
    let (status, _, body) = get_headers(
        &app,
        &format!("/enroll/{}/context", "x".repeat(129)),
        &[("cookie", &cookie)],
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(json(&body)["code"], "invalid-session");

    let token = "mtenr_browser_test_token";
    app.state
        .depot
        .enrollment_token_create(NewEnrollmentToken {
            token_sha256: mttx_api_backend::crypto::hash_secret(token),
            tenant_id: tenant.clone(),
            mode: Some(ManagementMode::DeviceOwner),
            expires_at: fixed_time().add_minutes(15),
            created_at: fixed_time(),
        })
        .await
        .unwrap();
    let token_key = DeviceKey::generate();
    let token_start = start_request(
        &token_key,
        ManagementMode::DeviceOwner,
        pkce("token-flow-verifier"),
        "token-state".to_owned(),
        Some(token.to_owned()),
        None,
    );
    let (status, body) = mdm_call(&app, "/mdm/v1/enroll/sessions", &token_start).await;
    assert_eq!(status, StatusCode::CREATED, "{}", body_text(&body));
    let token_session = serde_json::from_slice::<Value>(&body).unwrap()["session_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let (status, _, body) = get_headers(
        &app,
        &format!("/enroll/{token_session}/context"),
        &[("cookie", &cookie)],
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(json(&body)["code"], "token-enrollment");

    let (status, _, body) = post_json(
        &app,
        &decide_path,
        &[("cookie", &cookie)],
        json!({ "decision": "deny" }),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(json(&body)["code"], "csrf-failed");
    let (csrf_pair, csrf_token) = csrf_headers(&app).await;
    let (status, _, body) = post_json(
        &app,
        &decide_path,
        &session_csrf_headers(&csrf_pair, &csrf_token),
        json!({ "decision": "deny" }),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
    assert_eq!(json(&body)["code"], "not-signed-in");

    let (status, _, body) = post_json(
        &app,
        &decide_path,
        &session_csrf_headers(&cookie, &csrf),
        json!({ "decision": "deny" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let denied = json(&body);
    assert_eq!(denied["status"], "denied");
    let denied_url = Url::parse(denied["redirect_to"].as_str().unwrap()).unwrap();
    assert_eq!(denied_url.scheme(), "mattrax");
    assert_eq!(denied_url.host_str(), Some("enroll"));
    let denied_query: std::collections::HashMap<_, _> = denied_url
        .query_pairs()
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect();
    assert_eq!(
        denied_query.get("session").map(String::as_str),
        Some(session.as_str())
    );
    assert_eq!(
        denied_query.get("state").map(String::as_str),
        Some("enroll-state")
    );
    assert_eq!(
        denied_query.get("error").map(String::as_str),
        Some("access_denied")
    );
    assert!(!denied_query.contains_key("code"));

    let (status, _, body) = post_json(
        &app,
        &decide_path,
        &session_csrf_headers(&cookie, &csrf),
        json!({ "decision": "approve" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let approved = json(&body);
    assert_eq!(approved["status"], "approved");
    let approved_url = Url::parse(approved["redirect_to"].as_str().unwrap()).unwrap();
    let approved_query: std::collections::HashMap<_, _> = approved_url
        .query_pairs()
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect();
    let code = approved_query
        .get("code")
        .cloned()
        .expect("authorization code");
    assert_eq!(approved_query.get("error"), None);
    let session_id = android_dm_protocol::EnrollmentSessionId::new(session.clone());
    let stored = app
        .state
        .depot
        .enrollment_session_get(&session_id)
        .await
        .unwrap()
        .expect("session row");
    assert_eq!(stored.approver, Some(owner.clone()));
    assert_eq!(stored.approved_at, Some(fixed_time()));
    assert_eq!(
        stored.code_sha256,
        Some(enrollment::enrollment_code_hash(&code).to_vec())
    );

    let (status, _, body) = post_json(
        &app,
        &decide_path,
        &session_csrf_headers(&cookie, &csrf),
        json!({ "decision": "approve" }),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(json(&body)["code"], "session-handled");

    let complete = {
        let transcript = envelope::enrollment_complete_transcript(&session_id, &code, verifier);
        EnrollmentCompleteRequest {
            code: code.clone(),
            pkce_verifier: verifier.to_owned(),
            proof: key.sign(&transcript),
        }
    };
    let (status, body) = mdm_call(
        &app,
        &format!("/mdm/v1/enroll/sessions/{session}/complete"),
        &complete,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{}", body_text(&body));
    let enrolled: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(enrolled["tenant_id"], tenant.as_str());
    assert_eq!(enrolled["mode"], "work_profile");
    let device_id = enrolled["device_id"].as_str().unwrap();
    let device = app
        .state
        .depot
        .device_get(&tenant, &android_dm_protocol::DeviceId::new(device_id))
        .await
        .unwrap()
        .expect("enrolled device row");
    assert_eq!(device.approved_by, Some(owner.clone()));
    assert_eq!(device.mode, ManagementMode::WorkProfile);

    let (status, _, body) = get_headers(&app, &context_path, &[("cookie", &cookie)]).await;
    assert_eq!(status, StatusCode::GONE, "{body}");
    assert_eq!(json(&body)["code"], "session-consumed");
    let (status, _, body) = post_json(
        &app,
        &decide_path,
        &session_csrf_headers(&cookie, &csrf),
        json!({ "decision": "approve" }),
    )
    .await;
    assert_eq!(status, StatusCode::GONE, "{body}");

    let (expiring_session, _, _) =
        start_email_enrollment(&app, "bob@acme.example", "other-pkce-verifier").await;
    app.clock.advance_seconds(16 * 60);
    let (status, _, body) = get_headers(
        &app,
        &format!("/enroll/{expiring_session}/context"),
        &[("cookie", &cookie)],
    )
    .await;
    assert_eq!(status, StatusCode::GONE, "{body}");
    assert_eq!(json(&body)["code"], "session-expired");
    let (status, _, body) = post_json(
        &app,
        &format!("/enroll/{expiring_session}"),
        &session_csrf_headers(&cookie, &csrf),
        json!({ "decision": "deny" }),
    )
    .await;
    assert_eq!(status, StatusCode::GONE, "{body}");
}

#[tokio::test]
async fn user_approval_assigns_the_signed_in_user_not_the_requested_email() {
    let app = setup(Registration::Disabled, None, true, fixed_time()).await;
    let owner = Email::parse("owner@acme.example").unwrap();
    let tenant = mttx_testkit::new_id::<TenantId>();
    let mut config = resolved_config(&tenant, "Acme");
    config.tenant.sso = Some(SsoConfig {
        providers: vec![SsoProvider {
            id: "oidc".to_owned(),
            name: None,
            protocol: SsoProtocol::Oidc,
            allowed_domains: vec!["acme.example".to_owned()],
            saml: None,
            oidc: Some(OidcConfig {
                issuer: Text::Plain("https://idp.acme.example".to_owned()),
                client_id: Text::Plain("client".to_owned()),
                client_secret: None,
                scopes: vec!["openid".to_owned(), "email".to_owned()],
                email_claim: None,
                name_claim: None,
            }),
        }],
    });
    create_tenant_with_config(&app, &tenant, "Acme", &owner, &config).await;
    app.state
        .depot
        .tenant_domain_set(&tenant, Some("acme.example"))
        .await
        .unwrap();

    let bob = Email::parse("bob@acme.example").unwrap();
    let session_id = mttx_testkit::new_id::<SessionId>();
    app.state
        .depot
        .session_create(NewSession {
            email: bob.clone(),
            session_id: session_id.clone(),
            kind: SessionKind::Browser,
            principal: SessionPrincipal::User,
            client_id: "mttx-web".to_owned(),
            scopes: String::new(),
            idp: Some(format!("{tenant}~oidc")),
            refresh_id: None,
            refresh_secret_sha256: None,
            access_id: None,
            access_secret_sha256: None,
            created_at: fixed_time(),
            session_expires_at: fixed_time().add_days(1),
            access_expires_at: None,
        })
        .await
        .unwrap();
    let (csrf_pair, csrf) = csrf_headers(&app).await;
    let cookie = format!("{csrf_pair}; mttx_session={}", session_id.as_str());

    let (session, _, _) =
        start_email_enrollment(&app, "alice@acme.example", "user-approval-verifier").await;

    let (status, _, body) = get_headers(
        &app,
        &format!("/enroll/{session}/context"),
        &[("cookie", &cookie)],
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let context = json(&body);
    assert_eq!(context["signed_in"]["email"], "bob@acme.example");
    assert_eq!(context["assigned_user_email"], "bob@acme.example");
    assert_eq!(context["requested_email"], "alice@acme.example");

    let (status, _, body) = post_json(
        &app,
        &format!("/enroll/{session}"),
        &session_csrf_headers(&cookie, &csrf),
        json!({ "decision": "approve" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let stored = app
        .state
        .depot
        .enrollment_session_get(&android_dm_protocol::EnrollmentSessionId::new(session))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(stored.approver, Some(bob));
}
