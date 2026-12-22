#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::disallowed_macros,
    reason = "test code reads the wall clock and OS randomness"
)]
//! Tenant Services linking, outbox reactions and email transport choice,
//! driven through the API against a fake Services HTTP server.

#![allow(clippy::unwrap_used)]

use base64::Engine as _;
use mttx_api::{StartAppleApnsResponse, StartTenantLinkResponse, TenantLinkStatus};
use mttx_depot::{
    AppleApnsImport, NewServiceOutboxRow, ServiceOutboxKind, ServiceOutboxState as OutboxState,
    TenantServiceLinkStatus,
};
use mttx_domain::{Actor, Timestamp};
use mttx_services_sdk::SigningKey;
use mttx_services_sdk::signing::{body_sha256, canonical_request, verify_ml_dsa_65};
use mttx_testkit::{
    FakeHttp, FakeResponse, StatusCode, TestResponseExt as _, TestServer, TestTenant,
};
use serde_json::{Value, json};

fn unique_link_id() -> String {
    format!("tl_{}", mttx_testkit::new_ulid())
}

fn create_link_response(link_id: &str) -> FakeResponse {
    FakeResponse::json(
        StatusCode::OK,
        &json!({
            "link_id": link_id,
            "authorize_url": format!("https://mattrax.app/services/authorize/{link_id}"),
            "user_code": "ABCD-EFGH",
            "expires_at": mttx_testkit::now().add_seconds(3600).unix_timestamp(),
        }),
    )
    .header("Mattrax-Billing-Status", "none")
}

fn tenant_response(tenant: &TestTenant, link_id: &str, status: &str) -> FakeResponse {
    FakeResponse::json(
        StatusCode::OK,
        &json!({
            "link_id": link_id,
            "kind": "self_hosted",
            "status": status,
            "tenant_name": "Acme",
            "server_origin": "http://mattrax.test",
            "local_tenant_id": tenant.id.to_string(),
        }),
    )
    .header("Mattrax-Billing-Status", "trialing")
}

fn error_response(status: StatusCode, code: &str) -> FakeResponse {
    FakeResponse::json(status, &json!({ "code": code, "message": code }))
}

async fn start_link(server: &TestServer, tenant: &TestTenant) -> StartTenantLinkResponse {
    server
        .post(format!("/api/v1/tenants/{}/services/link", tenant.id))
        .bearer(&tenant.token)
        .json(json!({}))
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json()
}

async fn linked_tenant(server: &TestServer, fake: &FakeHttp) -> (TestTenant, String, SigningKey) {
    let tenant = server.tenant().await;
    let link_id = unique_link_id();
    fake.enqueue(create_link_response(&link_id));
    let created = start_link(server, &tenant).await;
    assert_eq!(created.status, TenantLinkStatus::Pending);
    assert_eq!(created.link_id, link_id);
    let link = server
        .depot()
        .tenant_service_link_get(&tenant.id)
        .await
        .unwrap()
        .unwrap();
    let encrypted = std::str::from_utf8(link.encrypted_private_key.as_deref().unwrap()).unwrap();
    let der = server
        .state
        .crypto
        .decrypt_bytes(
            &format!("mattrax tenant service link {} {}", tenant.id, link_id),
            encrypted,
        )
        .unwrap();
    let key = SigningKey::from_pkcs8_der(&der).unwrap();
    fake.enqueue(tenant_response(&tenant, &link_id, "active"));
    mttx_api_backend::services::poll_pending_links(&server.state)
        .await
        .unwrap();
    assert_eq!(
        server
            .depot()
            .tenant_service_link_get(&tenant.id)
            .await
            .unwrap()
            .unwrap()
            .status,
        TenantServiceLinkStatus::Active
    );
    (tenant, link_id, key)
}

async fn insert_email_row(server: &TestServer, tenant: &TestTenant) -> String {
    let id = format!("so_{}", mttx_testkit::new_ulid());
    let payload = json!({
        "template_id": "login_code",
        "to": "user@example.test",
        "params": { "code": "123456" },
    })
    .to_string();
    let encrypted = server
        .state
        .crypto
        .encrypt_bytes(
            &mttx_api_backend::services::outbox_payload_purpose(&id),
            payload.as_bytes(),
        )
        .unwrap();
    let now = server.state.now();
    server
        .depot()
        .service_outbox_insert(NewServiceOutboxRow {
            id: id.clone(),
            tenant_id: tenant.id.clone(),
            kind: ServiceOutboxKind::Email,
            payload: encrypted,
            next_attempt_at: now,
            expires_at: now.add_days(1),
            created_at: now,
        })
        .await
        .unwrap();
    id
}

#[tokio::test]
async fn services_outbox_success_signs_the_request_and_clears_errors() {
    let fake = FakeHttp::start().await;
    let server = TestServer::builder()
        .without_mail()
        .services_url(fake.url())
        .build()
        .await;
    let (tenant, link_id, key) = linked_tenant(&server, &fake).await;
    let row_id = insert_email_row(&server, &tenant).await;
    fake.enqueue(
        FakeResponse::json(StatusCode::OK, &json!({ "message_id": "msg_1" }))
            .header("Mattrax-Billing-Status", "active"),
    );
    mttx_api_backend::services::process_outbox_due(&server.state)
        .await
        .unwrap();
    let row = server
        .depot()
        .service_outbox_get(&tenant.id, &row_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(row.state, OutboxState::Done);
    assert_eq!(row.result.as_deref(), Some("msg_1"));
    assert_eq!(row.attempts, 1);
    let link = server
        .depot()
        .tenant_service_link_get(&tenant.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(link.billing_status.as_deref(), Some("active"));
    assert!(link.last_success_at.is_some());
    assert!(link.last_error_code.is_none());

    let request = fake.requests().last().unwrap().clone();
    assert_eq!(request.method, mttx_testkit::Method::POST);
    assert_eq!(request.path, "/services/api/v1/tenants/me/email");
    assert_eq!(
        request.header("x-mattrax-request-id"),
        Some(row_id.as_str())
    );
    assert_eq!(request.header("x-mattrax-key-id"), Some(link_id.as_str()));
    let authorization = request.header("authorization").unwrap();
    let signature = authorization
        .strip_prefix("Mattrax-Signature ml-dsa-65=")
        .unwrap();
    let signature = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(signature)
        .unwrap();
    let canonical = canonical_request(
        "POST",
        &request.path,
        request.header("x-mattrax-timestamp").unwrap(),
        request.header("x-mattrax-request-id").unwrap(),
        &body_sha256(&request.body),
        request.header("x-mattrax-key-id").unwrap(),
    );
    verify_ml_dsa_65(&key.public_key_raw(), canonical.as_bytes(), &signature).unwrap();
}

#[tokio::test]
async fn billing_required_keeps_the_row_and_warns() {
    let fake = FakeHttp::start().await;
    let server = TestServer::builder()
        .without_mail()
        .services_url(fake.url())
        .build()
        .await;
    let (tenant, _link_id, _key) = linked_tenant(&server, &fake).await;
    let row_id = insert_email_row(&server, &tenant).await;
    fake.enqueue(
        error_response(StatusCode::PAYMENT_REQUIRED, "billing_required")
            .header("Mattrax-Billing-Status", "unpaid"),
    );
    mttx_api_backend::services::process_outbox_due(&server.state)
        .await
        .unwrap();
    let row = server
        .depot()
        .service_outbox_get(&tenant.id, &row_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(row.state, OutboxState::Pending);
    assert_eq!(row.attempts, 1);
    assert!(row.next_attempt_at > server.state.now());
    assert!(
        row.last_error
            .as_deref()
            .unwrap()
            .contains("billing_required")
    );
    let link = server
        .depot()
        .tenant_service_link_get(&tenant.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(link.last_error_code.as_deref(), Some("billing_required"));
    assert_eq!(link.billing_status.as_deref(), Some("unpaid"));

    let services = server
        .get(format!("/api/v1/tenants/{}/services", tenant.id))
        .bearer(&tenant.token)
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json_value();
    let codes: Vec<&str> = services["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|warning| warning["code"].as_str())
        .collect();
    assert!(codes.contains(&"services_billing_required"), "{codes:?}");
    assert!(codes.contains(&"services_outbox_stuck"), "{codes:?}");
}

#[tokio::test]
async fn rate_limited_waits_for_retry_after() {
    let fake = FakeHttp::start().await;
    let server = TestServer::builder()
        .without_mail()
        .services_url(fake.url())
        .build()
        .await;
    let (tenant, _link_id, _key) = linked_tenant(&server, &fake).await;
    let row_id = insert_email_row(&server, &tenant).await;
    let before = server.state.now();
    fake.enqueue(
        error_response(StatusCode::TOO_MANY_REQUESTS, "rate_limited").header("retry-after", "42"),
    );
    mttx_api_backend::services::process_outbox_due(&server.state)
        .await
        .unwrap();
    let row = server
        .depot()
        .service_outbox_get(&tenant.id, &row_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(row.state, OutboxState::Pending);
    let wait = row.next_attempt_at.unix_timestamp() - before.unix_timestamp();
    assert!((41..=43).contains(&wait), "waited {wait}s");
    let link = server
        .depot()
        .tenant_service_link_get(&tenant.id)
        .await
        .unwrap()
        .unwrap();
    assert!(link.last_error_code.is_none());
}

#[tokio::test]
async fn link_revoked_and_key_replaced_fail_pending_rows() {
    for (code, expected, clears_key) in [
        ("link_revoked", TenantServiceLinkStatus::Revoked, false),
        ("link_key_replaced", TenantServiceLinkStatus::Replaced, true),
    ] {
        let fake = FakeHttp::start().await;
        let server = TestServer::builder()
            .without_mail()
            .services_url(fake.url())
            .build()
            .await;
        let (tenant, _link_id, _key) = linked_tenant(&server, &fake).await;
        let row_id = insert_email_row(&server, &tenant).await;
        fake.enqueue(error_response(StatusCode::FORBIDDEN, code));
        mttx_api_backend::services::process_outbox_due(&server.state)
            .await
            .unwrap();
        let row = server
            .depot()
            .service_outbox_get(&tenant.id, &row_id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(row.state, OutboxState::Failed);
        let link = server
            .depot()
            .tenant_service_link_get(&tenant.id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(link.status, expected);
        assert_eq!(link.encrypted_private_key.is_none(), clears_key);
        let services = server
            .get(format!("/api/v1/tenants/{}/services", tenant.id))
            .bearer(&tenant.token)
            .send()
            .await
            .assert_status(StatusCode::OK)
            .json_value();
        let codes: Vec<&str> = services["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|warning| warning["code"].as_str())
            .collect();
        let expected_warning = if clears_key {
            "services_link_replaced"
        } else {
            "services_link_revoked"
        };
        assert!(codes.contains(&expected_warning), "{codes:?}");
    }
}

#[tokio::test]
async fn signature_invalid_and_bug_codes_fail_without_retrying() {
    let fake = FakeHttp::start().await;
    let server = TestServer::builder()
        .without_mail()
        .services_url(fake.url())
        .build()
        .await;
    let (tenant, _link_id, _key) = linked_tenant(&server, &fake).await;
    let row = insert_email_row(&server, &tenant).await;
    fake.enqueue(error_response(
        StatusCode::UNAUTHORIZED,
        "signature_invalid",
    ));
    mttx_api_backend::services::process_outbox_due(&server.state)
        .await
        .unwrap();
    let stored = server
        .depot()
        .service_outbox_get(&tenant.id, &row)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(stored.state, OutboxState::Failed);
    let link = server
        .depot()
        .tenant_service_link_get(&tenant.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(link.last_error_code.as_deref(), Some("signature_invalid"));
    let services = server
        .get(format!("/api/v1/tenants/{}/services", tenant.id))
        .bearer(&tenant.token)
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json_value();
    let codes: Vec<&str> = services["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|warning| warning["code"].as_str())
        .collect();
    assert!(codes.contains(&"services_signature_invalid"), "{codes:?}");

    let row = insert_email_row(&server, &tenant).await;
    fake.enqueue(error_response(
        StatusCode::BAD_REQUEST,
        "invalid_template_params",
    ));
    mttx_api_backend::services::process_outbox_due(&server.state)
        .await
        .unwrap();
    let stored = server
        .depot()
        .service_outbox_get(&tenant.id, &row)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(stored.state, OutboxState::Failed);
    assert_eq!(stored.attempts, 1);
}

#[tokio::test]
async fn relinking_over_a_pending_row_replaces_adopts_or_restarts() {
    let fake = FakeHttp::start().await;
    let server = TestServer::builder()
        .without_mail()
        .services_url(fake.url())
        .build()
        .await;
    let tenant = server.tenant().await;
    let first_id = unique_link_id();
    fake.enqueue(create_link_response(&first_id));
    let first = start_link(&server, &tenant).await;
    assert_eq!(first.link_id, first_id);

    // link_not_active: the server makes one signed GET with the old key, then replaces.
    let second_id = unique_link_id();
    fake.enqueue(error_response(StatusCode::FORBIDDEN, "link_not_active"));
    fake.enqueue(create_link_response(&second_id));
    let replaced = start_link(&server, &tenant).await;
    assert_eq!(replaced.link_id, second_id);
    assert_eq!(replaced.status, TenantLinkStatus::Pending);
    let requests = fake.requests();
    let get = requests
        .iter()
        .rev()
        .find(|request| request.method == mttx_testkit::Method::GET)
        .unwrap();
    assert_eq!(get.path, "/services/api/v1/tenants/me");
    assert_eq!(get.header("x-mattrax-key-id"), Some(first_id.as_str()));
    let post = requests.last().unwrap();
    assert_eq!(post.path, "/services/api/v1/tenant-links");
    assert!(
        post.header("x-mattrax-key-id")
            .unwrap()
            .starts_with("sha256:")
    );

    // Active on the Worker: the server adopts the link without calling create again.
    fake.enqueue(tenant_response(&tenant, &second_id, "active"));
    let before = fake.requests().len();
    let adopted = start_link(&server, &tenant).await;
    assert_eq!(adopted.status, TenantLinkStatus::Active);
    assert_eq!(adopted.link_id, second_id);
    assert_eq!(fake.requests().len(), before + 1);
    assert_eq!(
        fake.requests().last().unwrap().method,
        mttx_testkit::Method::GET
    );
    assert_eq!(
        server
            .depot()
            .tenant_service_link_get(&tenant.id)
            .await
            .unwrap()
            .unwrap()
            .status,
        TenantServiceLinkStatus::Active
    );

    // link_not_found on a pending row deletes it and starts over.
    let other = server.tenant().await;
    let stale_id = unique_link_id();
    fake.enqueue(create_link_response(&stale_id));
    start_link(&server, &other).await;
    let fresh_id = unique_link_id();
    fake.enqueue(error_response(StatusCode::NOT_FOUND, "link_not_found"));
    fake.enqueue(create_link_response(&fresh_id));
    let restarted = start_link(&server, &other).await;
    assert_eq!(restarted.link_id, fresh_id);
    let requests = fake.requests();
    let get = requests
        .iter()
        .rev()
        .find(|request| request.method == mttx_testkit::Method::GET)
        .unwrap();
    assert_eq!(get.header("x-mattrax-key-id"), Some(stale_id.as_str()));
    assert_eq!(
        requests.last().unwrap().path,
        "/services/api/v1/tenant-links"
    );
}

#[tokio::test]
async fn login_code_uses_smtp_when_configured_and_services_otherwise() {
    // SMTP (the capture mailer) is preferred when configured.
    let smtp_server = TestServer::new().await;
    let smtp_fake = FakeHttp::start().await;
    let smtp_tenant = smtp_server.tenant().await;
    let smtp_browser = smtp_server.browser().await;
    smtp_browser
        .start_email_login(smtp_tenant.owner.as_str())
        .await;
    let code = smtp_server.wait_for_code(smtp_tenant.owner.as_str()).await;
    assert_eq!(code.len(), 6);
    assert!(smtp_fake.requests().is_empty());

    // Without SMTP, an active linked tenant that lists the address sends via Services.
    let fake = FakeHttp::start().await;
    let server = TestServer::builder()
        .without_mail()
        .services_url(fake.url())
        .build()
        .await;
    let (tenant, link_id, _key) = linked_tenant(&server, &fake).await;
    let before = fake.requests().len();
    fake.enqueue(
        FakeResponse::json(StatusCode::OK, &json!({ "message_id": "msg_login" }))
            .header("Mattrax-Billing-Status", "trialing"),
    );
    let browser = server.browser().await;
    let login_id = browser.start_email_login(tenant.owner.as_str()).await;
    assert!(!login_id.is_empty());
    let request = fake.requests().last().unwrap().clone();
    assert_eq!(request.path, "/services/api/v1/tenants/me/email");
    assert_eq!(request.header("x-mattrax-key-id"), Some(link_id.as_str()));
    assert_eq!(fake.requests().len(), before + 1);
    let body: Value = request.json();
    assert_eq!(body["template_id"], "login_code");
    assert_eq!(body["to"], tenant.owner.as_str());
    assert!(body["params"]["code"].as_str().unwrap().len() == 6);
    let link = server
        .depot()
        .tenant_service_link_get(&tenant.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(link.billing_status.as_deref(), Some("trialing"));

    // A Services failure is returned to the person signing in, not hidden.
    fake.enqueue(error_response(
        StatusCode::SERVICE_UNAVAILABLE,
        "services_unavailable",
    ));
    let response = server
        .browser()
        .await
        .post("/auth/email/start")
        .json(json!({ "email": tenant.owner.as_str() }))
        .send()
        .await;
    response.assert_error(StatusCode::SERVICE_UNAVAILABLE, "email-send-failed");
}

#[tokio::test]
async fn ses_sends_login_codes_and_queued_email_without_services() {
    let services = FakeHttp::start().await;
    let ses = FakeHttp::start().await;
    let server = TestServer::builder()
        .without_mail()
        .services_url(services.url())
        .ses_url(ses.url())
        .build()
        .await;
    let tenant = server.tenant().await;

    ses.enqueue(FakeResponse::json(
        StatusCode::OK,
        &json!({ "MessageId": "ses-login" }),
    ));
    server
        .browser()
        .await
        .start_email_login(tenant.owner.as_str())
        .await;
    let request = ses.requests().last().unwrap().clone();
    assert_eq!(request.path, "/v2/email/outbound-emails");
    assert!(
        request
            .header("authorization")
            .unwrap()
            .starts_with("AWS4-HMAC-SHA256 Credential=AKIDTEST/")
    );
    assert_eq!(request.header("x-amz-security-token"), Some("test-token"));
    let body = request.json();
    assert_eq!(body["FromEmailAddress"], "Mattrax <hello@mattrax.app>");
    assert_eq!(body["Destination"]["ToAddresses"][0], tenant.owner.as_str());
    let content = &body["Content"]["Simple"];
    assert_eq!(content["Subject"]["Data"], "Your Mattrax sign-in code");
    assert!(
        content["Body"]["Html"]["Data"]
            .as_str()
            .unwrap()
            .contains("Use this code to sign in to Acme at mattrax.test.")
    );

    let row_id = insert_email_row(&server, &tenant).await;
    ses.enqueue(FakeResponse::json(
        StatusCode::OK,
        &json!({ "MessageId": "ses-queued" }),
    ));
    mttx_api_backend::services::process_outbox_due(&server.state)
        .await
        .unwrap();
    let row = server
        .depot()
        .service_outbox_get(&tenant.id, &row_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(row.state, OutboxState::Done);
    assert_eq!(row.result.as_deref(), Some("ses-queued"));

    let rejected = insert_email_row(&server, &tenant).await;
    ses.enqueue(
        FakeResponse::json(
            StatusCode::BAD_REQUEST,
            &json!({ "message": "Email address is not verified." }),
        )
        .header("x-amzn-ErrorType", "MessageRejected"),
    );
    mttx_api_backend::services::process_outbox_due(&server.state)
        .await
        .unwrap();
    let row = server
        .depot()
        .service_outbox_get(&tenant.id, &rejected)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(row.state, OutboxState::Failed);

    assert!(services.requests().is_empty());
}

#[tokio::test]
async fn apns_signing_queues_an_outbox_row_and_reads_the_plist() {
    let fake = FakeHttp::start().await;
    let server = TestServer::builder()
        .without_mail()
        .services_url(fake.url())
        .build()
        .await;
    let (tenant, _link_id, _key) = linked_tenant(&server, &fake).await;
    let before = fake.requests().len();
    let created: StartAppleApnsResponse = server
        .post(format!("/api/v1/tenants/{}/apple/apns/requests", tenant.id))
        .bearer(&tenant.token)
        .json(json!({ "apple_id": "it@example.test" }))
        .send()
        .await
        .assert_status(StatusCode::CREATED)
        .json();
    let outbox_id = created.outbox_id.expect("outbox id");
    assert_eq!(fake.requests().len(), before, "queued, not sent yet");
    let plist = base64::engine::general_purpose::STANDARD.encode(b"<plist/>");
    fake.enqueue(
        FakeResponse::json(StatusCode::OK, &json!({ "plist": plist }))
            .header("Mattrax-Billing-Status", "trialing"),
    );
    mttx_api_backend::services::process_outbox_due(&server.state)
        .await
        .unwrap();
    let item = server
        .get(format!(
            "/api/v1/tenants/{}/services/outbox/{outbox_id}",
            tenant.id
        ))
        .bearer(&tenant.token)
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json_value();
    assert_eq!(item["state"], "done");
    assert_eq!(item["result"], plist.as_str());
    let requests = fake.requests();
    let request = requests.last().unwrap();
    assert_eq!(request.path, "/services/api/v1/tenants/me/apns/sign");
    assert_eq!(
        request.header("x-mattrax-request-id"),
        Some(outbox_id.as_str())
    );
    let status = server
        .get(format!("/api/v1/tenants/{}/apple/apns", tenant.id))
        .bearer(&tenant.token)
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json_value();
    assert_eq!(status["pending"]["state"], "signed");
}

#[tokio::test]
async fn apns_expiry_emails_are_queued_once_per_threshold_and_account() {
    let fake = FakeHttp::start().await;
    let server = TestServer::builder()
        .without_mail()
        .services_url(fake.url())
        .build()
        .await;
    let (tenant, _link_id, _key) = linked_tenant(&server, &fake).await;
    let identity = server
        .install_apns(&tenant, mttx_testkit::APPLE_TOPIC)
        .await;
    let records = server
        .depot()
        .apple_apns_request_list(&tenant.id)
        .await
        .unwrap();
    let id = records[0].id.clone();
    let now = server.state.now();
    let actor = Actor::Account {
        email: tenant.owner.clone(),
    };
    let complete = |not_after: Timestamp| AppleApnsImport {
        certificate_pem: identity.certificate_pem.clone(),
        topic: mttx_testkit::APPLE_TOPIC.to_owned(),
        fingerprint: identity.certificate.fingerprint_sha256(),
        not_before: now.add_seconds(-60),
        not_after,
        imported_by: actor.clone(),
        imported_at: now,
    };
    server
        .depot()
        .apple_apns_request_complete(&tenant.id, &id, complete(now.add_days(20)))
        .await
        .unwrap();
    mttx_api_backend::services::check_apns_expiry_notices(&server.state)
        .await
        .unwrap();
    mttx_api_backend::services::check_apns_expiry_notices(&server.state)
        .await
        .unwrap();
    let rows = server
        .depot()
        .service_outbox_list_for_tenant(&tenant.id)
        .await
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].kind, ServiceOutboxKind::Email);
    assert_eq!(rows[0].state, OutboxState::Pending);
    let link = server
        .depot()
        .tenant_service_link_get(&tenant.id)
        .await
        .unwrap()
        .unwrap();
    assert!(link.apns_expiry_notice.as_deref().unwrap().ends_with(":30"));

    // Crossing the 7-day threshold queues a second email, once.
    server
        .depot()
        .apple_apns_request_complete(&tenant.id, &id, complete(now.add_days(5)))
        .await
        .unwrap();
    mttx_api_backend::services::check_apns_expiry_notices(&server.state)
        .await
        .unwrap();
    mttx_api_backend::services::check_apns_expiry_notices(&server.state)
        .await
        .unwrap();
    let rows = server
        .depot()
        .service_outbox_list_for_tenant(&tenant.id)
        .await
        .unwrap();
    assert_eq!(rows.len(), 2);
    let link = server
        .depot()
        .tenant_service_link_get(&tenant.id)
        .await
        .unwrap()
        .unwrap();
    assert!(link.apns_expiry_notice.as_deref().unwrap().ends_with(":7"));
}

#[tokio::test]
async fn retry_refreshes_the_link_and_drains_the_outbox_now() {
    let fake = FakeHttp::start().await;
    let server = TestServer::builder()
        .without_mail()
        .services_url(fake.url())
        .build()
        .await;
    let (tenant, link_id, _key) = linked_tenant(&server, &fake).await;
    let row_id = format!("so_{}", mttx_testkit::new_ulid());
    let payload = json!({
        "template_id": "login_code",
        "to": "user@example.test",
        "params": { "code": "123456" },
    })
    .to_string();
    let encrypted = server
        .state
        .crypto
        .encrypt_bytes(
            &mttx_api_backend::services::outbox_payload_purpose(&row_id),
            payload.as_bytes(),
        )
        .unwrap();
    let now = server.state.now();
    server
        .depot()
        .service_outbox_insert(NewServiceOutboxRow {
            id: row_id.clone(),
            tenant_id: tenant.id.clone(),
            kind: ServiceOutboxKind::Email,
            payload: encrypted,
            next_attempt_at: now.add_days(1),
            expires_at: now.add_days(2),
            created_at: now,
        })
        .await
        .unwrap();
    fake.enqueue(tenant_response(&tenant, &link_id, "active"));
    fake.enqueue(
        FakeResponse::json(StatusCode::OK, &json!({ "message_id": "retried" }))
            .header("Mattrax-Billing-Status", "active"),
    );
    let before = fake.requests().len();
    let response = server
        .post(format!("/api/v1/tenants/{}/services/retry", tenant.id))
        .bearer(&tenant.token)
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json_value();
    assert_eq!(response["link"]["status"], "active");
    assert_eq!(response["link"]["billing_status"], "active");
    let requests = fake.requests();
    assert_eq!(requests.len(), before + 2);
    assert_eq!(requests[before].path, "/services/api/v1/tenants/me");
    assert_eq!(
        requests[before + 1].path,
        "/services/api/v1/tenants/me/email"
    );
    let row = server
        .depot()
        .service_outbox_get(&tenant.id, &row_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(row.state, OutboxState::Done);
    assert_eq!(row.result.as_deref(), Some("retried"));
}

#[tokio::test]
async fn unlink_revokes_locally_even_when_services_is_unreachable() {
    let fake = FakeHttp::start().await;
    let server = TestServer::builder()
        .without_mail()
        .services_url(fake.url())
        .build()
        .await;
    let (tenant, _link_id, _key) = linked_tenant(&server, &fake).await;
    fake.enqueue(FakeResponse::status(StatusCode::NO_CONTENT));
    let response = server
        .delete(format!("/api/v1/tenants/{}/services", tenant.id))
        .bearer(&tenant.token)
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json_value();
    assert_eq!(response["link"]["status"], "revoked");
    let link = server
        .depot()
        .tenant_service_link_get(&tenant.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(link.status, TenantServiceLinkStatus::Revoked);
    assert!(link.encrypted_private_key.is_none());

    let fake = FakeHttp::start().await;
    let server = TestServer::builder()
        .without_mail()
        .services_url(fake.url())
        .build()
        .await;
    let (tenant, _link_id, _key) = linked_tenant(&server, &fake).await;
    drop(fake);
    let response = server
        .delete(format!("/api/v1/tenants/{}/services", tenant.id))
        .bearer(&tenant.token)
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json_value();
    assert_eq!(response["link"]["status"], "revoked");
    let codes: Vec<&str> = response["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|warning| warning["code"].as_str())
        .collect();
    assert!(codes.contains(&"services_unlink_failed"), "{codes:?}");
    let link = server
        .depot()
        .tenant_service_link_get(&tenant.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(link.status, TenantServiceLinkStatus::Revoked);
    assert!(link.encrypted_private_key.is_none());
}

#[tokio::test]
async fn rekey_swaps_in_place_and_code_invalid_keeps_the_old_key() {
    let fake = FakeHttp::start().await;
    let server = TestServer::builder()
        .without_mail()
        .services_url(fake.url())
        .build()
        .await;
    let (tenant, link_id, old_key) = linked_tenant(&server, &fake).await;
    let old_fingerprint = old_key.fingerprint();
    fake.enqueue(
        FakeResponse::json(StatusCode::OK, &json!({ "link_id": link_id }))
            .header("Mattrax-Billing-Status", "active"),
    );
    let started = server
        .post(format!("/api/v1/tenants/{}/services/link", tenant.id))
        .bearer(&tenant.token)
        .json(json!({ "rekey_of": link_id, "code": "CODE-1234" }))
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json::<StartTenantLinkResponse>();
    assert_eq!(started.status, TenantLinkStatus::Active);
    assert_ne!(started.fingerprint, old_fingerprint);
    let request = fake.requests().last().unwrap().clone();
    assert_eq!(request.method, mttx_testkit::Method::POST);
    assert_eq!(
        request.path,
        format!("/services/api/v1/tenant-links/{link_id}/rekey")
    );
    assert!(
        request
            .header("x-mattrax-key-id")
            .unwrap()
            .starts_with("sha256:")
    );
    assert_eq!(request.json()["code"], "CODE-1234");
    let link = server
        .depot()
        .tenant_service_link_get(&tenant.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(link.status, TenantServiceLinkStatus::Active);
    assert!(link.next_private_key.is_none());
    let encrypted = std::str::from_utf8(link.encrypted_private_key.as_deref().unwrap()).unwrap();
    let der = server
        .state
        .crypto
        .decrypt_bytes(
            &format!("mattrax tenant service link {} {}", tenant.id, link_id),
            encrypted,
        )
        .unwrap();
    let current_key = SigningKey::from_pkcs8_der(&der).unwrap();
    assert_eq!(current_key.fingerprint(), started.fingerprint);

    fake.enqueue(error_response(StatusCode::FORBIDDEN, "code_invalid"));
    server
        .post(format!("/api/v1/tenants/{}/services/link", tenant.id))
        .bearer(&tenant.token)
        .json(json!({ "rekey_of": link_id, "code": "WRONG" }))
        .send()
        .await
        .assert_error(StatusCode::FORBIDDEN, "code_invalid");
    let link = server
        .depot()
        .tenant_service_link_get(&tenant.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(link.status, TenantServiceLinkStatus::Active);
    assert!(link.next_private_key.is_none());
    let encrypted = std::str::from_utf8(link.encrypted_private_key.as_deref().unwrap()).unwrap();
    let der = server
        .state
        .crypto
        .decrypt_bytes(
            &format!("mattrax tenant service link {} {}", tenant.id, link_id),
            encrypted,
        )
        .unwrap();
    assert_eq!(
        SigningKey::from_pkcs8_der(&der).unwrap().fingerprint(),
        started.fingerprint
    );
}

#[tokio::test]
async fn cloud_billing_endpoints_are_not_enabled_without_a_platform_key() {
    let server = TestServer::new().await;
    let tenant = server.tenant().await;
    for path in ["checkout", "portal"] {
        server
            .post(format!(
                "/api/v1/tenants/{}/services/cloud/{path}",
                tenant.id
            ))
            .bearer(&tenant.token)
            .send()
            .await
            .assert_error(StatusCode::NOT_IMPLEMENTED, "cloud-not-enabled");
    }
}

#[tokio::test]
async fn outbox_rows_expire_and_are_pruned_by_age() {
    let fake = FakeHttp::start().await;
    let server = TestServer::builder()
        .without_mail()
        .services_url(fake.url())
        .build()
        .await;
    let (tenant, _link_id, _key) = linked_tenant(&server, &fake).await;
    let now = server.state.now();
    let expired_id = format!("so_{}", mttx_testkit::new_ulid());
    let payload = server
        .state
        .crypto
        .encrypt_bytes(
            &mttx_api_backend::services::outbox_payload_purpose(&expired_id),
            b"{}",
        )
        .unwrap();
    server
        .depot()
        .service_outbox_insert(NewServiceOutboxRow {
            id: expired_id.clone(),
            tenant_id: tenant.id.clone(),
            kind: ServiceOutboxKind::Email,
            payload,
            next_attempt_at: now.add_seconds(-60),
            expires_at: now.add_seconds(-1),
            created_at: now.add_days(-1),
        })
        .await
        .unwrap();
    mttx_api_backend::services::process_outbox_due(&server.state)
        .await
        .unwrap();
    let expired = server
        .depot()
        .service_outbox_get(&tenant.id, &expired_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(expired.state, OutboxState::Failed);
    assert_eq!(expired.last_error.as_deref(), Some("expired"));

    // Done rows are removed eight days after completion; failed rows only after thirty.
    let done_id = insert_email_row(&server, &tenant).await;
    fake.enqueue(
        FakeResponse::json(StatusCode::OK, &json!({ "message_id": "done" }))
            .header("Mattrax-Billing-Status", "active"),
    );
    mttx_api_backend::services::process_outbox_due(&server.state)
        .await
        .unwrap();
    let mut done = server
        .depot()
        .service_outbox_get(&tenant.id, &done_id)
        .await
        .unwrap()
        .unwrap();
    done.completed_at = Some(now.add_days(-8));
    server.depot().service_outbox_save(&done).await.unwrap();
    let mut expired = server
        .depot()
        .service_outbox_get(&tenant.id, &expired_id)
        .await
        .unwrap()
        .unwrap();
    expired.completed_at = Some(now.add_days(-8));
    server.depot().service_outbox_save(&expired).await.unwrap();
    mttx_api_backend::services::process_outbox_due(&server.state)
        .await
        .unwrap();
    assert!(
        server
            .depot()
            .service_outbox_get(&tenant.id, &done_id)
            .await
            .unwrap()
            .is_none(),
        "done row older than 7 days is pruned"
    );
    assert!(
        server
            .depot()
            .service_outbox_get(&tenant.id, &expired_id)
            .await
            .unwrap()
            .is_some(),
        "failed row younger than 30 days is kept"
    );
    let mut expired = server
        .depot()
        .service_outbox_get(&tenant.id, &expired_id)
        .await
        .unwrap()
        .unwrap();
    expired.completed_at = Some(now.add_days(-31));
    server.depot().service_outbox_save(&expired).await.unwrap();
    mttx_api_backend::services::process_outbox_due(&server.state)
        .await
        .unwrap();
    assert!(
        server
            .depot()
            .service_outbox_get(&tenant.id, &expired_id)
            .await
            .unwrap()
            .is_none(),
        "failed row older than 30 days is pruned"
    );
}
