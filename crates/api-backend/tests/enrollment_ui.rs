mod common;

use android_dm_policy::ManagementMode;
use android_dm_protocol::{EnrollmentCompleteRequest, EnrollmentStartRequest};
use bytes::Bytes;
use http::{Method, StatusCode};
use mttx_api::Registration;
use mttx_api_backend::enrollment;
use mttx_api_backend::management::{ListenerKind, handle_request};
use mttx_depot::NewEnrollmentToken;
use mttx_domain::{Email, TenantId};
use serde_json::{Value, json};
use url::Url;

use common::*;

fn make_csr() -> (Vec<u8>, String) {
    let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).unwrap();
    let params = rcgen::CertificateParams::default();
    let csr = params.serialize_request(&key).unwrap();
    let der = csr.der().to_vec();
    let pin = mttx_api_backend::pki::csr_spki_pin(&der).unwrap();
    (der, pin)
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
    let response = handle_request(
        &app.state,
        ListenerKind::Normal,
        None,
        &Method::POST,
        &uri,
        &headers,
        bytes,
    )
    .await;
    let status = response.status();
    let body = http_body_util::BodyExt::collect(response.into_body())
        .await
        .unwrap()
        .to_bytes()
        .to_vec();
    (status, body)
}

async fn start_email_enrollment(app: &TestApp, email: &str, verifier: &str) -> (String, String) {
    let (csr, pin) = make_csr();
    let start = EnrollmentStartRequest {
        mode: ManagementMode::WorkProfile,
        csr_der_b64: base64::Engine::encode(&base64::engine::general_purpose::STANDARD, &csr),
        csr_public_key_sha256: pin.clone(),
        pkce_challenge: pkce(verifier),
        state: "enroll-state".to_owned(),
        token: None,
        email: Some(Email::parse(email).unwrap()),
    };
    let (status, body) = mdm_call(app, "/mdm/v1/enroll/sessions", &start).await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "{}",
        String::from_utf8_lossy(&body)
    );
    let response: Value = serde_json::from_slice(&body).unwrap();
    let session = response["session_id"].as_str().unwrap().to_owned();
    assert_eq!(
        response["authorization_url"],
        format!("http://mattrax.test/enroll/{session}")
    );
    assert!(response["code"].is_null());
    (session, pin)
}

#[tokio::test]
async fn enrollment_approval_ui_authenticates_authorizes_and_completes() {
    let app = setup(Registration::Disabled, None, true, fixed_time()).await;
    let owner = Email::parse("owner@acme.example").unwrap();
    let tenant = TenantId::generate();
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
    let (session, pin) = start_email_enrollment(&app, "alice@acme.example", verifier).await;
    let context_path = format!("/enroll/{session}/context");
    let decide_path = format!("/enroll/{session}");

    // The approval screen requires a signed-in browser session.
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
    assert_eq!(context["assigned_user_email"], "alice@acme.example");

    // Unknown and malformed session ids fail distinctly.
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

    // Token-flow enrollment sessions cannot be approved in the browser.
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
    let (csr, csr_pin) = make_csr();
    let token_start = EnrollmentStartRequest {
        mode: ManagementMode::DeviceOwner,
        csr_der_b64: base64::Engine::encode(&base64::engine::general_purpose::STANDARD, &csr),
        csr_public_key_sha256: csr_pin,
        pkce_challenge: pkce("token-flow-verifier"),
        state: "token-state".to_owned(),
        token: Some(token.to_owned()),
        email: None,
    };
    let (status, body) = mdm_call(&app, "/mdm/v1/enroll/sessions", &token_start).await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "{}",
        String::from_utf8_lossy(&body)
    );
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

    // Decisions require a valid CSRF cookie/header pair and a browser session.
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
        &[("cookie", &csrf_pair), ("x-csrf-token", &csrf_token)],
        json!({ "decision": "deny" }),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
    assert_eq!(json(&body)["code"], "not-signed-in");

    // Denying returns the callback URI and leaves the session approvable.
    let (status, _, body) = post_json(
        &app,
        &decide_path,
        &[("cookie", &cookie), ("x-csrf-token", &csrf)],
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

    // Approving mints the browser authorization code and records the approver.
    let (status, _, body) = post_json(
        &app,
        &decide_path,
        &[("cookie", &cookie), ("x-csrf-token", &csrf)],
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

    // A second decision is rejected as already handled.
    let (status, _, body) = post_json(
        &app,
        &decide_path,
        &[("cookie", &cookie), ("x-csrf-token", &csrf)],
        json!({ "decision": "approve" }),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(json(&body)["code"], "session-handled");

    // The device completes with the code and PKCE verifier, consuming the session.
    let complete = EnrollmentCompleteRequest {
        code: code.clone(),
        pkce_verifier: verifier.to_owned(),
    };
    let (status, body) = mdm_call(
        &app,
        &format!("/mdm/v1/enroll/sessions/{session}/complete"),
        &complete,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&body));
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

    // Consumed sessions are gone for both reading and deciding.
    let (status, _, body) = get_headers(&app, &context_path, &[("cookie", &cookie)]).await;
    assert_eq!(status, StatusCode::GONE, "{body}");
    assert_eq!(json(&body)["code"], "session-consumed");
    let (status, _, body) = post_json(
        &app,
        &decide_path,
        &[("cookie", &cookie), ("x-csrf-token", &csrf)],
        json!({ "decision": "approve" }),
    )
    .await;
    assert_eq!(status, StatusCode::GONE, "{body}");

    // Expired sessions are likewise gone.
    let (expiring_session, _) =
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
        &[("cookie", &cookie), ("x-csrf-token", &csrf)],
        json!({ "decision": "deny" }),
    )
    .await;
    assert_eq!(status, StatusCode::GONE, "{body}");
}
