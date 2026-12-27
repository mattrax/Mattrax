#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::disallowed_macros,
    reason = "test code reads the wall clock and OS randomness"
)]
#![allow(clippy::unwrap_used)]
//! Deployments that reference secrets and files, the access they grant, and
//! the warnings that must be acknowledged before approval.

use mttx_api_backend::state::file_key;
use mttx_config_schema::ResolvedConfig;
use mttx_domain::{Deployment, DeploymentDetail, DeploymentState, Email, FileInfo, Sha256};
use mttx_testkit::{
    StatusCode, TestResponse, TestResponseExt as _, TestServer, TestTenant, file_ref,
    minimal_config, secret_ref, unique_email,
};
use serde_json::{Value, json};

fn tenant_path(tenant: &TestTenant, rest: &str) -> String {
    format!("/api/v1/tenants/{}{rest}", tenant.id)
}

fn base_config(tenant: &TestTenant) -> Value {
    serde_json::to_value(minimal_config(&tenant.id, &tenant.owner)).expect("configuration JSON")
}

fn with_admin(tenant: &TestTenant, email: &Email) -> Value {
    let mut config = base_config(tenant);
    config["tenant"]["access"]
        .as_array_mut()
        .unwrap()
        .push(json!({ "provider": "mattrax", "email": email.as_str(), "role": "administrator" }));
    config
}

async fn try_create(server: &TestServer, tenant: &TestTenant, config: &Value) -> TestResponse {
    server
        .post_as(tenant_path(tenant, "/deployments"), &tenant.token)
        .json(json!({ "config": config }))
        .send()
        .await
}

async fn try_approve(
    server: &TestServer,
    tenant: &TestTenant,
    version: u32,
    force: bool,
) -> TestResponse {
    server
        .post_as(
            tenant_path(tenant, &format!("/deployments/{version}/approve")),
            &tenant.token,
        )
        .json(json!({ "force": force }))
        .send()
        .await
}

#[tokio::test]
async fn stale_and_missing_secret_references_are_reported_by_pointer() {
    let server = TestServer::new().await;
    let tenant = server.tenant().await;
    server
        .create_secret_version(&tenant, "sso-secret", "one")
        .await;
    server
        .create_secret_version(&tenant, "sso-secret", "two")
        .await;

    let with_support = |version: u32, name: &str| {
        let mut config = base_config(&tenant);
        config["tenant"]["support"] = json!({
            "name": { "$secret": name, "version": version },
            "email": { "$secret": name, "version": version },
        });
        config
    };

    let stale = try_create(&server, &tenant, &with_support(1, "sso-secret"))
        .await
        .assert_error(StatusCode::UNPROCESSABLE_ENTITY, "invalid-secrets")
        .json_value();
    assert!(stale["issues"].as_array().unwrap().iter().any(|issue| {
        issue["code"] == "stale-secret" && issue["message"].as_str().unwrap().contains("sso-secret")
    }));

    let missing = try_create(&server, &tenant, &with_support(2, "missing-secret"))
        .await
        .assert_error(StatusCode::UNPROCESSABLE_ENTITY, "invalid-secrets")
        .json_value();
    assert!(missing["issues"].as_array().unwrap().iter().any(|issue| {
        issue["code"] == "missing-secret"
            && issue["message"]
                .as_str()
                .unwrap()
                .contains("missing-secret")
    }));
}

#[tokio::test]
async fn deployments_snapshot_their_files_and_the_config_they_were_given() {
    let server = TestServer::new().await;
    let tenant = server.tenant().await;
    let email = server
        .create_secret_version(&tenant, "support-email", "help@acme.example")
        .await;
    let file_bytes = b"icon-bytes".to_vec();
    let file = FileInfo {
        sha256: Sha256::from_bytes(&file_bytes),
        size: file_bytes.len() as u64,
    };
    let mut config = base_config(&tenant);
    config["tenant"]["support"] = json!({
        "name": "Help",
        "email": secret_ref(&email.name, email.version.get()),
    });
    config["tenant"]["icon"] = file_ref(&file);

    let problem = try_create(&server, &tenant, &config)
        .await
        .assert_error(StatusCode::UNPROCESSABLE_ENTITY, "missing-files")
        .json_value();
    assert_eq!(problem["issues"][0]["code"], "missing-file");
    assert!(
        problem["issues"][0]["message"]
            .as_str()
            .unwrap()
            .contains(file.sha256.as_hex())
    );

    server
        .state
        .storage
        .put(&file_key(&tenant.id, &file.sha256), &file_bytes)
        .await
        .unwrap();
    let created: Deployment = try_create(&server, &tenant, &config)
        .await
        .assert_status(StatusCode::CREATED)
        .json();
    assert_eq!(created.version.get(), 2);
    assert_eq!(created.state, DeploymentState::Pending);

    let detail: DeploymentDetail = server
        .get_as(tenant_path(&tenant, "/deployments/2"), &tenant.token)
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json();
    assert_eq!(detail.secrets, [email.reference()]);
    assert_eq!(detail.files, [file]);

    let stored: ResolvedConfig = server
        .get_as(tenant_path(&tenant, "/deployments/2/config"), &tenant.token)
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json();
    assert_eq!(
        stored,
        serde_json::from_value::<ResolvedConfig>(config).unwrap()
    );

    for path in ["/deployments/99", "/deployments/99/config"] {
        server
            .get_as(tenant_path(&tenant, path), &tenant.token)
            .send()
            .await
            .assert_error(StatusCode::NOT_FOUND, "deployment-not-found");
    }
    let stranger = server.session_for(&unique_email("stranger")).await;
    server
        .get_as(tenant_path(&tenant, "/deployments/2"), &stranger)
        .send()
        .await
        .assert_error(StatusCode::FORBIDDEN, "no-access");
}

#[tokio::test]
async fn removing_an_administrator_locks_them_out() {
    let server = TestServer::new().await;
    let tenant = server.tenant().await;
    let bob = unique_email("bob");
    let bob_token = server.session_for(&bob).await;
    let tenant_root = tenant_path(&tenant, "");

    server
        .get_as(&tenant_root, &bob_token)
        .send()
        .await
        .assert_error(StatusCode::FORBIDDEN, "no-access");

    server.deploy(&tenant, &with_admin(&tenant, &bob)).await;
    server
        .get_as(&tenant_root, &bob_token)
        .send()
        .await
        .assert_status(StatusCode::OK);

    let removal = server
        .create_deployment(&tenant, &base_config(&tenant))
        .await;
    server.approve_deployment(&tenant, &removal, false).await;

    server
        .get_as(&tenant_root, &bob_token)
        .send()
        .await
        .assert_error(StatusCode::FORBIDDEN, "no-access");
    server
        .get_as(&tenant_root, &tenant.token)
        .send()
        .await
        .assert_status(StatusCode::OK);
}

#[tokio::test]
async fn a_stale_base_needs_force_and_forcing_makes_it_active() {
    let server = TestServer::new().await;
    let tenant = server.tenant().await;
    server.deploy(&tenant, &base_config(&tenant)).await;

    let mut third = base_config(&tenant);
    third["tenant"]["name"] = json!("Third");
    let mut fourth = base_config(&tenant);
    fourth["tenant"]["name"] = json!("Fourth");
    let third = server.create_deployment(&tenant, &third).await;
    let fourth = server.create_deployment(&tenant, &fourth).await;
    assert_eq!(third.base.map(|version| version.get()), Some(2));
    assert_eq!(fourth.base.map(|version| version.get()), Some(2));

    server.approve_deployment(&tenant, &third, false).await;
    let problem = try_approve(&server, &tenant, fourth.version.get(), false)
        .await
        .assert_error(StatusCode::CONFLICT, "unacknowledged-warnings")
        .json_value();
    assert_eq!(problem["issues"][0]["code"], "stale-base");
    assert!(
        problem["issues"][0]["message"]
            .as_str()
            .unwrap()
            .contains("base 2, active 3")
    );

    let forced = server.approve_deployment(&tenant, &fourth, true).await;
    assert_eq!(forced.state, DeploymentState::Active);
    let record: Value = server
        .get_as(tenant_path(&tenant, ""), &tenant.token)
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json_value();
    assert_eq!(record["active_deployment"], 4);
}
