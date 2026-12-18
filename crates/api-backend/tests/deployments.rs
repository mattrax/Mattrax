//! Creating, approving, promoting and listing deployments.

#![allow(clippy::unwrap_used)]

use mttx_domain::{Actor, Deployment, DeploymentDetail, DeploymentStatus, Email, Tenant};
use mttx_testkit::{
    StatusCode, TestResponse, TestServer, TestTenant, config_json, file_ref, secret_ref,
};
use serde_json::{Value, json};

fn deployments_path(tenant: &TestTenant) -> String {
    format!("/api/v1/tenants/{}/deployments", tenant.id)
}

fn deployment_path(tenant: &TestTenant, suffix: impl std::fmt::Display) -> String {
    format!("{}/{suffix}", deployments_path(tenant))
}

async fn try_create(server: &TestServer, tenant: &TestTenant, config: &Value) -> TestResponse {
    tenant
        .post(server, deployments_path(tenant))
        .json(&json!({ "config": config, "message": "change" }))
        .send()
        .await
}

async fn try_approve(
    server: &TestServer,
    tenant: &TestTenant,
    version: u32,
    force: bool,
) -> TestResponse {
    tenant
        .post(
            server,
            deployment_path(tenant, format!("{version}/approve")),
        )
        .json(&json!({ "force": force }))
        .send()
        .await
}

async fn try_promote(server: &TestServer, tenant: &TestTenant, version: u32) -> TestResponse {
    tenant
        .post(
            server,
            deployment_path(tenant, format!("{version}/promote")),
        )
        .send()
        .await
}

async fn get_detail(server: &TestServer, tenant: &TestTenant, version: u32) -> DeploymentDetail {
    tenant
        .get(server, deployment_path(tenant, version))
        .json_status(StatusCode::OK)
        .await
}

async fn active_deployment(server: &TestServer, tenant: &TestTenant) -> Option<u32> {
    let tenant: Tenant = tenant
        .get(server, format!("/api/v1/tenants/{}", tenant.id))
        .json_status(StatusCode::OK)
        .await;
    tenant.active_deployment.map(|version| version.get())
}

/// A configuration whose accounts are exactly `emails`.
fn config_with_accounts(tenant: &TestTenant, emails: &[&str]) -> Value {
    let mut config = config_json(tenant);
    config["accounts"] = emails
        .iter()
        .map(|email| json!({ "email": email }))
        .collect();
    config
}

fn owner_actor(tenant: &TestTenant) -> Actor {
    Actor::Account {
        email: tenant.owner.clone(),
    }
}

async fn list_deployments(server: &TestServer, tenant: &TestTenant, query: &str) -> Value {
    let path = if query.is_empty() {
        deployments_path(tenant)
    } else {
        format!("{}?{query}", deployments_path(tenant))
    };
    tenant.get(server, path).value_status(StatusCode::OK).await
}

#[tokio::test]
async fn new_deployment_is_pending_and_records_its_inputs() {
    let server = TestServer::new().await;
    let tenant = server.tenant().await;
    let icon = server.upload_file(&tenant, b"icon bytes").await;
    let domain = server.put_secret(&tenant, "domain", "acme.example").await;
    let mut config = config_json(&tenant);
    config["tenant"]["icon"] = file_ref(&icon);
    config["tenant"]["domain"] = secret_ref(&domain.name, domain.version);

    let created: Deployment = try_create(&server, &tenant, &config).await.created().json();
    assert_eq!(created.version.get(), 1);
    assert_eq!(created.status, DeploymentStatus::Pending);
    assert!(!created.active);
    assert_eq!(created.base, None);
    assert_eq!(created.message.as_deref(), Some("change"));
    assert_eq!(created.created_by, owner_actor(&tenant));
    let detail = get_detail(&server, &tenant, 1).await;
    assert_eq!(detail.secrets, [domain.reference()]);
    assert_eq!(detail.files, [icon]);
    assert_eq!(active_deployment(&server, &tenant).await, None);
    let stored: Value = tenant
        .get(&server, deployment_path(&tenant, "1/config"))
        .json_status(StatusCode::OK)
        .await;
    assert_eq!(stored["tenant"]["icon"], config["tenant"]["icon"]);
    assert_eq!(stored["tenant"]["domain"], config["tenant"]["domain"]);
}

#[tokio::test]
async fn configuration_for_another_tenant_is_rejected() {
    let server = TestServer::new().await;
    let acme = server.tenant_named("Acme").await;
    let globex = server.tenant_named("Globex").await;
    let problem = try_create(&server, &acme, &config_json(&globex))
        .await
        .assert_error(StatusCode::UNPROCESSABLE_ENTITY, "invalid-config")
        .json_value();
    assert_eq!(problem["issues"][0]["code"], "tenant-mismatch");

    // A configuration that does not name its tenant yet is accepted.
    let mut unlinked = config_json(&acme);
    unlinked["tenant"].as_object_mut().unwrap().remove("id");
    try_create(&server, &acme, &unlinked).await.created();
}

#[tokio::test]
async fn tenant_name_in_configuration_must_not_be_blank() {
    let server = TestServer::new().await;
    let tenant = server.tenant().await;
    let mut config = config_json(&tenant);
    config["tenant"]["name"] = json!("   ");
    let problem = try_create(&server, &tenant, &config)
        .await
        .assert_error(StatusCode::UNPROCESSABLE_ENTITY, "invalid-config")
        .json_value();
    assert_eq!(problem["issues"][0]["pointer"], "/tenant/name");
}

#[tokio::test]
async fn account_emails_must_be_valid_literals() {
    let server = TestServer::new().await;
    let tenant = server.tenant().await;
    let secret = server
        .put_secret(&tenant, "email", "admin@example.test")
        .await;
    let mut invalid = config_json(&tenant);
    invalid["accounts"] = json!([
        { "email": tenant.owner.as_str() },
        { "email": "not-an-email" },
        { "email": secret_ref(&secret.name, 1) },
    ]);
    let problem = try_create(&server, &tenant, &invalid)
        .await
        .assert_error(StatusCode::UNPROCESSABLE_ENTITY, "invalid-config")
        .json_value();
    let pointers: Vec<&str> = problem["issues"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|issue| issue["code"] == "invalid-account")
        .map(|issue| issue["pointer"].as_str().unwrap())
        .collect();
    assert_eq!(pointers, ["/accounts/1/email", "/accounts/2/email"]);
}

#[tokio::test]
async fn referenced_files_must_be_uploaded_to_this_tenant() {
    let server = TestServer::new().await;
    let acme = server.tenant_named("Acme").await;
    let globex = server.tenant_named("Globex").await;
    let icon = server.upload_file(&acme, b"acme icon").await;
    let mut config = config_json(&globex);
    config["tenant"]["icon"] = file_ref(&icon);
    let problem = try_create(&server, &globex, &config)
        .await
        .assert_error(StatusCode::UNPROCESSABLE_ENTITY, "missing-files")
        .json_value();
    assert_eq!(problem["issues"][0]["code"], "missing-file");
    server.upload_file(&globex, b"acme icon").await;
    try_create(&server, &globex, &config).await.created();
}

#[tokio::test]
async fn approving_makes_the_deployment_active() {
    let server = TestServer::new().await;
    let tenant = server.tenant().await;
    server
        .create_deployment(&tenant, &config_json(&tenant))
        .await;

    let approved: Deployment = try_approve(&server, &tenant, 1, false).await.ok().json();
    assert_eq!(approved.status, DeploymentStatus::Approved);
    assert!(approved.active);
    assert_eq!(approved.approved_by, Some(owner_actor(&tenant)));
    assert_eq!(active_deployment(&server, &tenant).await, Some(1));
    // Approving again conflicts, even with force.
    for force in [false, true] {
        try_approve(&server, &tenant, 1, force)
            .await
            .assert_error(StatusCode::CONFLICT, "not-pending");
    }
    // The next deployment is based on the active one.
    let next = server
        .create_deployment(&tenant, &config_json(&tenant))
        .await;
    assert_eq!(next.base.map(|version| version.get()), Some(1));
}

#[tokio::test]
async fn approve_requires_force_when_the_active_deployment_changed_since_creation() {
    let server = TestServer::new().await;
    let tenant = server.tenant().await;
    let config = config_json(&tenant);
    let first = server.create_deployment(&tenant, &config).await;
    let second = server.create_deployment(&tenant, &config).await;
    server.approve_deployment(&tenant, &first, false).await;

    let problem = try_approve(&server, &tenant, second.version.get(), false)
        .await
        .assert_error(StatusCode::CONFLICT, "unacknowledged-warnings")
        .json_value();
    assert_eq!(problem["issues"][0]["code"], "stale-base");
    assert_eq!(active_deployment(&server, &tenant).await, Some(1));
    assert_eq!(
        get_detail(&server, &tenant, 2).await.deployment.status,
        DeploymentStatus::Pending
    );

    let forced = server.approve_deployment(&tenant, &second, true).await;
    assert!(forced.active);
    assert_eq!(forced.warnings[0].code, "stale-base");
    assert_eq!(active_deployment(&server, &tenant).await, Some(2));
    assert_eq!(
        get_detail(&server, &tenant, 2).await.deployment.warnings,
        forced.warnings
    );
}

#[tokio::test]
async fn only_approved_deployments_can_be_promoted() {
    let server = TestServer::new().await;
    let tenant = server.tenant().await;
    server
        .create_deployment(&tenant, &config_json(&tenant))
        .await;
    try_promote(&server, &tenant, 1)
        .await
        .assert_error(StatusCode::CONFLICT, "not-approved");
    assert_eq!(active_deployment(&server, &tenant).await, None);
}

#[tokio::test]
async fn promoting_an_earlier_deployment_rolls_back_to_it() {
    let server = TestServer::new().await;
    let tenant = server.tenant().await;
    let mut first_config = config_json(&tenant);
    first_config["tenant"]["name"] = json!("First");
    server.deploy(&tenant, &first_config).await;
    server.deploy(&tenant, &config_json(&tenant)).await;
    assert_eq!(active_deployment(&server, &tenant).await, Some(2));

    let promoted: Deployment = try_promote(&server, &tenant, 1).await.ok().json();
    assert!(promoted.active);
    assert_eq!(active_deployment(&server, &tenant).await, Some(1));
    let list = list_deployments(&server, &tenant, "").await;
    assert_eq!(list["active"], 1);
    let active_flags: Vec<(u64, bool)> = list["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| {
            (
                item["version"].as_u64().unwrap(),
                item["active"].as_bool().unwrap(),
            )
        })
        .collect();
    assert_eq!(active_flags, [(2, false), (1, true)]);

    // Promoting the active deployment again is harmless.
    try_promote(&server, &tenant, 1).await.ok();
    assert_eq!(active_deployment(&server, &tenant).await, Some(1));
}

#[tokio::test]
async fn accounts_in_the_active_deployment_control_access() {
    let server = TestServer::new().await;
    let tenant = server.tenant().await;
    let admin = Email::parse("admin@example.test").unwrap();
    let admin_token = server.token_for(&admin, &mttx_testkit::all_scopes()).await;
    let tenant_path = format!("/api/v1/tenants/{}", tenant.id);
    let status_for_admin = || async {
        server
            .get(&tenant_path)
            .bearer(&admin_token)
            .send()
            .await
            .status
    };
    assert_eq!(status_for_admin().await, StatusCode::NOT_FOUND);

    // Emails in configuration match regardless of case.
    server
        .deploy(
            &tenant,
            &config_with_accounts(&tenant, &[tenant.owner.as_str(), "Admin@Example.TEST"]),
        )
        .await;
    assert_eq!(status_for_admin().await, StatusCode::OK);
    server
        .deploy(
            &tenant,
            &config_with_accounts(&tenant, &[tenant.owner.as_str()]),
        )
        .await;
    assert_eq!(status_for_admin().await, StatusCode::NOT_FOUND);

    // Rolling back restores the accounts of the earlier deployment.
    try_promote(&server, &tenant, 1).await.ok();
    assert_eq!(status_for_admin().await, StatusCode::OK);
}

#[tokio::test]
async fn pending_deployments_do_not_change_access() {
    let server = TestServer::new().await;
    let tenant = server.tenant().await;
    let admin = Email::parse("pending-admin@example.test").unwrap();
    let admin_token = server.token_for(&admin, &mttx_testkit::all_scopes()).await;
    server
        .create_deployment(&tenant, &config_with_accounts(&tenant, &[admin.as_str()]))
        .await;
    tenant
        .get(&server, format!("/api/v1/tenants/{}", tenant.id))
        .status(StatusCode::OK)
        .await;
    server
        .get(format!("/api/v1/tenants/{}", tenant.id))
        .bearer(&admin_token)
        .status(StatusCode::NOT_FOUND)
        .await;
}

#[tokio::test]
async fn list_pages_through_deployments_newest_first() {
    let server = TestServer::new().await;
    let tenant = server.tenant().await;
    for _ in 0..5 {
        server
            .create_deployment(&tenant, &config_json(&tenant))
            .await;
    }
    let mut pages = Vec::new();
    let mut cursor: Option<u64> = None;
    loop {
        let query = match cursor {
            Some(cursor) => format!("limit=2&cursor={cursor}"),
            None => "limit=2".to_owned(),
        };
        let page = list_deployments(&server, &tenant, &query).await;
        let versions: Vec<u64> = page["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item["version"].as_u64().unwrap())
            .collect();
        pages.push(versions);
        cursor = page["next_cursor"].as_u64();
        if cursor.is_none() {
            break;
        }
    }
    assert_eq!(pages, [vec![5, 4], vec![3, 2], vec![1]]);
}

#[tokio::test]
async fn list_limit_is_clamped_and_exact_pages_have_no_next_cursor() {
    let server = TestServer::new().await;
    let tenant = server.tenant().await;
    for _ in 0..2 {
        server
            .create_deployment(&tenant, &config_json(&tenant))
            .await;
    }
    let zero = list_deployments(&server, &tenant, "limit=0").await;
    assert_eq!(zero["items"].as_array().unwrap().len(), 1);
    assert_eq!(zero["next_cursor"], 2);
    let exact = list_deployments(&server, &tenant, "limit=2").await;
    assert_eq!(exact["items"].as_array().unwrap().len(), 2);
    assert!(exact["next_cursor"].is_null());
    let huge = list_deployments(&server, &tenant, "limit=4294967295").await;
    assert_eq!(huge["items"].as_array().unwrap().len(), 2);
    let past_the_end = list_deployments(&server, &tenant, "cursor=1").await;
    assert!(past_the_end["items"].as_array().unwrap().is_empty());
}

#[tokio::test]
async fn unknown_deployments_are_not_found() {
    let server = TestServer::new().await;
    let tenant = server.tenant().await;
    server
        .create_deployment(&tenant, &config_json(&tenant))
        .await;
    for path in ["2", "2/config"] {
        tenant
            .get(&server, deployment_path(&tenant, path))
            .error(StatusCode::NOT_FOUND, "deployment-not-found")
            .await;
    }
    try_approve(&server, &tenant, 2, true)
        .await
        .assert_error(StatusCode::NOT_FOUND, "deployment-not-found");
    try_promote(&server, &tenant, 2)
        .await
        .assert_error(StatusCode::NOT_FOUND, "deployment-not-found");
    let zero = tenant
        .get(&server, deployment_path(&tenant, "0"))
        .send()
        .await;
    assert!(zero.status.is_client_error(), "{}", zero.status);
}

#[tokio::test]
async fn deployments_are_isolated_between_tenants() {
    let server = TestServer::new().await;
    let acme = server.tenant_named("Acme").await;
    let globex = server.tenant_named("Globex").await;
    server.create_deployment(&acme, &config_json(&acme)).await;

    // Globex's token cannot reach Acme's deployment through either tenant.
    for path in [
        format!("/api/v1/tenants/{}/deployments/1", acme.id),
        format!("/api/v1/tenants/{}/deployments/1/config", acme.id),
        format!("/api/v1/tenants/{}/deployments/1", globex.id),
    ] {
        server
            .get(&path)
            .bearer(&globex.token)
            .status(StatusCode::NOT_FOUND)
            .await;
    }
    server
        .post(format!("/api/v1/tenants/{}/deployments/1/approve", acme.id))
        .bearer(&globex.token)
        .json(&json!({}))
        .status(StatusCode::NOT_FOUND)
        .await;

    // Versions are numbered per tenant.
    let first_globex = server
        .create_deployment(&globex, &config_json(&globex))
        .await;
    assert_eq!(first_globex.version.get(), 1);
}

#[tokio::test]
async fn each_step_needs_its_own_scope() {
    let server = TestServer::new().await;
    let tenant = server.tenant().await;
    let reader = server.token_for(&tenant.owner, "deployments:read").await;
    let writer = server.token_for(&tenant.owner, "deployments:write").await;
    let approver = server.token_for(&tenant.owner, "deployments:approve").await;
    let config = config_json(&tenant);
    let create = |token: &str| {
        server
            .post(deployments_path(&tenant))
            .bearer(token)
            .json(&json!({ "config": &config }))
            .send()
    };
    create(&reader).await.assert_status(StatusCode::FORBIDDEN);
    create(&writer).await.created();
    let approve = |token: &str| {
        server
            .post(format!("{}/1/approve", deployments_path(&tenant)))
            .bearer(token)
            .json(&json!({}))
            .send()
    };
    for token in [&reader, &writer] {
        approve(token).await.assert_status(StatusCode::FORBIDDEN);
    }
    approve(&approver).await.ok();
    server
        .post(format!("{}/1/promote", deployments_path(&tenant)))
        .bearer(&approver)
        .status(StatusCode::FORBIDDEN)
        .await;
}
