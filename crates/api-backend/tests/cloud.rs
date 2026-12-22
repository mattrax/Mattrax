#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::disallowed_macros,
    reason = "test code reads the wall clock and OS randomness"
)]
//! Hosted Cloud provisioning, redirects, metering and the free-tier device limit.

#![allow(clippy::unwrap_used)]

use std::sync::Mutex;

use android_dm_policy::ManagementMode;
use base64::Engine as _;
use mttx_api::{Registration, TenantWarning};
use mttx_depot::{ServiceOutboxKind, TenantServiceLinkStatus};
use mttx_domain::{Clock, Email, TenantId, Timestamp};
use mttx_services_sdk::SigningKey;
use mttx_services_sdk::signing::{body_sha256, canonical_request, verify_ml_dsa_65};
use mttx_testkit::{FakeHttp, FakeResponse, StatusCode, TestServer, TestTenant, android_config};
use serde_json::{Value, json};

const ADMIN_TOKEN: &str = "admin-token-for-cloud-tests";

struct TestClock(Mutex<Timestamp>);

impl TestClock {
    fn new(now: Timestamp) -> Self {
        Self(Mutex::new(now))
    }

    fn set(&self, now: Timestamp) {
        *self.0.lock().unwrap() = now;
    }

    fn advance(&self, seconds: i64) {
        let mut now = self.0.lock().unwrap();
        *now = now.add_seconds(seconds);
    }
}

impl Clock for TestClock {
    fn now(&self) -> Timestamp {
        *self.0.lock().unwrap()
    }
}

fn platform_key() -> (SigningKey, String) {
    let key = SigningKey::generate(&mttx_domain::SystemEntropy);
    let encoded = base64::engine::general_purpose::STANDARD.encode(key.to_pkcs8_der().unwrap());
    (key, encoded)
}

async fn cloud_server_with_clock(
    fake: &FakeHttp,
    clock: std::sync::Arc<TestClock>,
    key: &str,
) -> TestServer {
    TestServer::builder()
        .without_mail()
        .admin_token(ADMIN_TOKEN)
        .registration(Registration::Admin)
        .services_url(fake.url())
        .cloud_platform_key(key)
        .clock(clock)
        .build()
        .await
}

fn hosted_link_response(link_id: &str, billing: &str) -> FakeResponse {
    FakeResponse::json(StatusCode::OK, &json!({ "link_id": link_id }))
        .header("Mattrax-Billing-Status", billing)
}

fn hosted_tenant_response(tenant: &TestTenant, link_id: &str, billing: &str) -> FakeResponse {
    FakeResponse::json(
        StatusCode::OK,
        &json!({
            "link_id": link_id,
            "kind": "hosted",
            "status": "active",
            "tenant_name": "Acme",
            "server_origin": "http://mattrax.test",
            "local_tenant_id": tenant.id.to_string(),
        }),
    )
    .header("Mattrax-Billing-Status", billing)
}

async fn create_cloud_tenant(
    server: &TestServer,
    fake: &FakeHttp,
    owner_email: &str,
) -> (TestTenant, String) {
    let link_id = format!("tl_{}", mttx_testkit::new_ulid());
    fake.enqueue(hosted_link_response(&link_id, "free"));
    let created = server
        .post("/api/v1/tenants")
        .bearer(ADMIN_TOKEN)
        .json(json!({ "name": "Acme", "owner_email": owner_email }))
        .send()
        .await
        .assert_status(StatusCode::CREATED)
        .json_value();
    let tenant = TestTenant {
        id: TenantId::parse(created["tenant"]["id"].as_str().unwrap()).unwrap(),
        owner: Email::parse(owner_email).unwrap(),
        token: created["owner_grant"]["access_token"]
            .as_str()
            .unwrap()
            .to_owned(),
    };
    (tenant, link_id)
}

#[tokio::test]
async fn creating_a_tenant_provisions_a_hosted_link_and_key() {
    let fake = FakeHttp::start().await;
    let (platform_key, encoded) = platform_key();
    let clock = std::sync::Arc::new(TestClock::new(
        Timestamp::from_unix_timestamp(1_800_000_000).unwrap(),
    ));
    let server = cloud_server_with_clock(&fake, clock.clone(), &encoded).await;
    let link_id = format!("tl_{}", mttx_testkit::new_ulid());
    fake.enqueue(hosted_link_response(&link_id, "free"));
    let owner = "owner@example.test";
    let created = server
        .post("/api/v1/tenants")
        .bearer(ADMIN_TOKEN)
        .json(json!({ "name": "Acme", "owner_email": owner }))
        .send()
        .await
        .assert_status(StatusCode::CREATED)
        .json_value();
    let tenant_id = TenantId::parse(created["tenant"]["id"].as_str().unwrap()).unwrap();

    let request = fake.requests().pop().unwrap();
    assert_eq!(request.method, mttx_testkit::Method::POST);
    assert_eq!(request.path, "/services/api/v1/internal/cloud/tenants");
    assert!(
        request
            .header("x-mattrax-key-id")
            .is_some_and(|id| id.starts_with("platform:"))
    );
    assert_eq!(
        request.header("x-mattrax-server-version"),
        Some(mttx_version::version!())
    );
    let body = request.json();
    assert_eq!(body["local_tenant_id"], tenant_id.to_string());
    assert_eq!(body["tenant_name"], "Acme");
    assert_eq!(body["server_origin"], "http://mattrax.test");
    assert_eq!(body["server_version"], mttx_version::version!());
    let public_key = base64::engine::general_purpose::STANDARD
        .decode(body["public_key"].as_str().unwrap())
        .unwrap();
    assert_eq!(
        public_key.len(),
        mttx_services_sdk::signing::PUBLIC_KEY_BYTES
    );
    let canonical = canonical_request(
        "POST",
        &request.path,
        request.header("x-mattrax-timestamp").unwrap(),
        request.header("x-mattrax-request-id").unwrap(),
        &body_sha256(&request.body),
        request.header("x-mattrax-key-id").unwrap(),
    );
    let signature = request
        .header("authorization")
        .unwrap()
        .strip_prefix("Mattrax-Signature ml-dsa-65=")
        .unwrap();
    let signature = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(signature)
        .unwrap();
    verify_ml_dsa_65(
        &platform_key.public_key_raw(),
        canonical.as_bytes(),
        &signature,
    )
    .unwrap();

    let link = server
        .depot()
        .tenant_service_link_get(&tenant_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(link.status, TenantServiceLinkStatus::Active);
    assert_eq!(link.link_id, link_id);
    assert_eq!(link.billing_status.as_deref(), Some("free"));
    let encrypted = std::str::from_utf8(link.encrypted_private_key.as_deref().unwrap()).unwrap();
    let der = server
        .state
        .crypto
        .decrypt_bytes(
            &format!("mattrax tenant service link {tenant_id} {link_id}"),
            encrypted,
        )
        .unwrap();
    assert_eq!(
        SigningKey::from_pkcs8_der(&der).unwrap().public_key_raw(),
        public_key
    );
}

#[tokio::test]
async fn failed_provisioning_keeps_the_key_and_retries() {
    let fake = FakeHttp::start().await;
    let (_, encoded) = platform_key();
    let clock = std::sync::Arc::new(TestClock::new(
        Timestamp::from_unix_timestamp(1_800_000_000).unwrap(),
    ));
    let server = cloud_server_with_clock(&fake, clock.clone(), &encoded).await;
    fake.enqueue(FakeResponse::json(
        StatusCode::SERVICE_UNAVAILABLE,
        &json!({ "code": "services_unavailable", "message": "down" }),
    ));
    let owner = "retry-owner@example.test";
    let created = server
        .post("/api/v1/tenants")
        .bearer(ADMIN_TOKEN)
        .json(json!({ "name": "Retry Co", "owner_email": owner }))
        .send()
        .await
        .assert_status(StatusCode::CREATED)
        .json_value();
    let tenant = TestTenant {
        id: TenantId::parse(created["tenant"]["id"].as_str().unwrap()).unwrap(),
        owner: Email::parse(owner).unwrap(),
        token: created["owner_grant"]["access_token"]
            .as_str()
            .unwrap()
            .to_owned(),
    };
    let pending = server
        .depot()
        .tenant_service_link_get(&tenant.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(pending.status, TenantServiceLinkStatus::Pending);
    assert!(pending.link_id.starts_with("cloud-pending:"));
    assert!(pending.encrypted_private_key.is_some());
    assert_eq!(
        pending.last_error_code.as_deref(),
        Some("services_unavailable")
    );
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
    assert!(codes.contains(&"services_link_error"), "{codes:?}");

    clock.advance(60);
    let link_id = format!("tl_{}", mttx_testkit::new_ulid());
    fake.enqueue(hosted_link_response(&link_id, "free"));
    mttx_api_backend::cloud::retry_provisioning(&server.state)
        .await
        .unwrap();
    let link = server
        .depot()
        .tenant_service_link_get(&tenant.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(link.status, TenantServiceLinkStatus::Active);
    assert_eq!(link.link_id, link_id);
    assert!(link.encrypted_private_key.is_some());
    assert!(link.last_error_code.is_none());
    let requests = fake.requests();
    assert_eq!(requests.len(), 2);
    assert_eq!(
        requests[0].json()["public_key"],
        requests[1].json()["public_key"]
    );
}

#[tokio::test]
async fn checkout_and_portal_return_urls_and_update_billing_status() {
    let fake = FakeHttp::start().await;
    let (_, encoded) = platform_key();
    let clock = std::sync::Arc::new(TestClock::new(
        Timestamp::from_unix_timestamp(1_800_000_000).unwrap(),
    ));
    let server = cloud_server_with_clock(&fake, clock, &encoded).await;
    let (tenant, link_id) = create_cloud_tenant(&server, &fake, "billing@example.test").await;

    fake.enqueue(
        FakeResponse::json(
            StatusCode::OK,
            &json!({ "checkout_url": "https://checkout.stripe.test/session" }),
        )
        .header("Mattrax-Billing-Status", "free"),
    );
    let checkout = server
        .post(format!(
            "/api/v1/tenants/{}/services/cloud/checkout",
            tenant.id
        ))
        .bearer(&tenant.token)
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json_value();
    assert_eq!(checkout["url"], "https://checkout.stripe.test/session");
    let request = fake.requests().pop().unwrap();
    assert_eq!(request.method, mttx_testkit::Method::POST);
    assert_eq!(
        request.path,
        format!("/services/api/v1/internal/cloud/tenants/{link_id}/checkout")
    );
    assert!(
        request
            .header("x-mattrax-key-id")
            .is_some_and(|id| id.starts_with("platform:"))
    );
    assert!(request.body.is_empty());

    fake.enqueue(
        FakeResponse::json(
            StatusCode::OK,
            &json!({ "url": "https://billing.stripe.test/portal" }),
        )
        .header("Mattrax-Billing-Status", "active"),
    );
    let portal = server
        .post(format!(
            "/api/v1/tenants/{}/services/cloud/portal",
            tenant.id
        ))
        .bearer(&tenant.token)
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json_value();
    assert_eq!(portal["url"], "https://billing.stripe.test/portal");
    let link = server
        .depot()
        .tenant_service_link_get(&tenant.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(link.billing_status.as_deref(), Some("active"));
}

#[tokio::test]
async fn usage_metering_uses_returned_period_and_reports_before_period_end() {
    let fake = FakeHttp::start().await;
    let (_, encoded) = platform_key();
    let start = Timestamp::from_unix_timestamp(1_800_000_000).unwrap();
    let clock = std::sync::Arc::new(TestClock::new(start));
    let server = cloud_server_with_clock(&fake, clock.clone(), &encoded).await;
    let (tenant, link_id) = create_cloud_tenant(&server, &fake, "usage@example.test").await;
    let period_start = start.unix_timestamp() - 1000;
    let period_end = start.unix_timestamp() + 3600;

    fake.enqueue(hosted_tenant_response(&tenant, &link_id, "active"));
    fake.enqueue(
        FakeResponse::json(
            StatusCode::OK,
            &json!({ "period_start": period_start, "period_end": period_end }),
        )
        .header("Mattrax-Billing-Status", "active"),
    );
    mttx_api_backend::cloud::run_cycle(&server.state)
        .await
        .unwrap();
    let requests = fake.requests();
    assert_eq!(requests.len(), 3); // provisioning + GET /tenants/me + usage
    let first_usage = &requests[2];
    assert_eq!(first_usage.method, mttx_testkit::Method::PUT);
    assert_eq!(
        first_usage.path,
        format!("/services/api/v1/internal/cloud/tenants/{link_id}/usage")
    );
    assert!(
        first_usage
            .header("x-mattrax-key-id")
            .is_some_and(|id| id.starts_with("platform:"))
    );
    assert_eq!(
        first_usage.json()["period_start"],
        start.unix_timestamp() - 34 * 24 * 3600
    );
    assert_eq!(first_usage.json()["active_devices"], 0);
    let link = server
        .depot()
        .tenant_service_link_get(&tenant.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(link.billing_status.as_deref(), Some("active"));

    // The hourly report is not repeated immediately.
    fake.enqueue(hosted_tenant_response(&tenant, &link_id, "active"));
    mttx_api_backend::cloud::run_cycle(&server.state)
        .await
        .unwrap();
    assert_eq!(fake.requests().len(), 4); // only the refresh

    // Within five minutes of the period end, send the final report.
    clock.set(Timestamp::from_unix_timestamp(period_end - 100).unwrap());
    let next_end = period_end + 2_592_000;
    fake.enqueue(hosted_tenant_response(&tenant, &link_id, "active"));
    fake.enqueue(
        FakeResponse::json(
            StatusCode::OK,
            &json!({ "period_start": period_end, "period_end": next_end }),
        )
        .header("Mattrax-Billing-Status", "active"),
    );
    mttx_api_backend::cloud::run_cycle(&server.state)
        .await
        .unwrap();
    let requests = fake.requests();
    let last = requests.last().unwrap();
    assert_eq!(
        last.path,
        format!("/services/api/v1/internal/cloud/tenants/{link_id}/usage")
    );
    assert_eq!(last.json()["period_start"], period_start);

    // The returned new period is now tracked; another cycle does not report early.
    clock.set(Timestamp::from_unix_timestamp(period_end + 100).unwrap());
    fake.enqueue(hosted_tenant_response(&tenant, &link_id, "active"));
    mttx_api_backend::cloud::run_cycle(&server.state)
        .await
        .unwrap();
    assert_eq!(fake.requests().len(), 7);
}

#[tokio::test]
async fn device_limit_warns_and_emails_admins_once() {
    let fake = FakeHttp::start().await;
    let (_, encoded) = platform_key();
    let start = mttx_testkit::now();
    let clock = std::sync::Arc::new(TestClock::new(start));
    let server = cloud_server_with_clock(&fake, clock.clone(), &encoded).await;
    let (tenant, link_id) = create_cloud_tenant(&server, &fake, "devices@example.test").await;

    server
        .deploy(
            &tenant,
            &android_config(&tenant, ManagementMode::DeviceOwner, Vec::new()),
        )
        .await;
    for _ in 0..6 {
        let device = server
            .enroll_android(&tenant, ManagementMode::DeviceOwner)
            .await;
        server
            .sync(&device, &device.sync_request())
            .await
            .assert_status(StatusCode::OK);
    }

    // Though the tenant is over the limit, the warning needs the free header.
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
    assert!(
        codes.contains(&TenantWarning::CLOUD_DEVICE_LIMIT),
        "{codes:?}"
    );

    fake.enqueue(hosted_tenant_response(&tenant, &link_id, "free"));
    mttx_api_backend::cloud::run_cycle(&server.state)
        .await
        .unwrap();
    let rows = server
        .depot()
        .service_outbox_list_for_tenant(&tenant.id)
        .await
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].kind, ServiceOutboxKind::Email);
    let encrypted = rows[0].payload.clone();
    let plaintext = server
        .state
        .crypto
        .decrypt_bytes(
            &mttx_api_backend::services::outbox_payload_purpose(&rows[0].id),
            &encrypted,
        )
        .unwrap();
    let payload: Value = serde_json::from_slice(&plaintext).unwrap();
    assert_eq!(payload["template_id"], "cloud_device_limit");
    assert_eq!(payload["to"], tenant.owner.as_str());
    assert_eq!(payload["params"]["active_devices"], 6);

    // Running the cycle again does not queue a second email.
    fake.enqueue(hosted_tenant_response(&tenant, &link_id, "free"));
    mttx_api_backend::cloud::run_cycle(&server.state)
        .await
        .unwrap();
    let rows = server
        .depot()
        .service_outbox_list_for_tenant(&tenant.id)
        .await
        .unwrap();
    assert_eq!(rows.len(), 1);

    // Once billing is active the warning disappears.
    let mut link = server
        .depot()
        .tenant_service_link_get(&tenant.id)
        .await
        .unwrap()
        .unwrap();
    link.billing_status = Some("active".to_owned());
    server
        .depot()
        .tenant_service_link_save(&link)
        .await
        .unwrap();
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
    assert!(
        !codes.contains(&TenantWarning::CLOUD_DEVICE_LIMIT),
        "{codes:?}"
    );
}
