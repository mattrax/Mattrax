//! Creating, approving, promoting and listing deployments.

#![allow(clippy::unwrap_used)]

use mttx_domain::{Actor, Deployment, DeploymentDetail, DeploymentStatus as Status, Email, Tenant};
use mttx_testkit::{
    StatusCode as Code, TestResponse, TestServer, TestTenant, config_json, file_ref, secret_ref,
};
use serde_json::{Value, json};

fn path(t: &TestTenant, suffix: impl std::fmt::Display) -> String {
    let suffix = suffix.to_string();
    if suffix.is_empty() {
        t.path("/deployments")
    } else {
        t.path(format!("/deployments/{suffix}"))
    }
}

async fn try_create(s: &TestServer, t: &TestTenant, config: &Value) -> TestResponse {
    t.post(s, path(t, ""))
        .json(&json!({ "config": config, "message": "change" }))
        .send()
        .await
}

async fn try_approve(s: &TestServer, t: &TestTenant, v: u32, force: bool) -> TestResponse {
    t.post(s, path(t, format!("{v}/approve")))
        .json(&json!({ "force": force }))
        .send()
        .await
}

async fn try_promote(s: &TestServer, t: &TestTenant, v: u32) -> TestResponse {
    t.post(s, path(t, format!("{v}/promote"))).send().await
}

async fn detail(s: &TestServer, t: &TestTenant, v: u32) -> DeploymentDetail {
    t.get(s, path(t, v)).json_status(Code::OK).await
}

async fn active(s: &TestServer, t: &TestTenant) -> Option<u32> {
    let row: Tenant = t.get(s, t.path("")).json_status(Code::OK).await;
    row.active_deployment.map(|v| v.get())
}

fn with_accounts(t: &TestTenant, emails: &[&str]) -> Value {
    let mut config = config_json(t);
    config["accounts"] = emails
        .iter()
        .map(|email| json!({ "email": email }))
        .collect();
    config
}

fn owner(t: &TestTenant) -> Actor {
    Actor::Account {
        email: t.owner.clone(),
    }
}

async fn list(s: &TestServer, t: &TestTenant, query: &str) -> Value {
    let path = if query.is_empty() {
        path(t, "")
    } else {
        format!("{}?{query}", path(t, ""))
    };
    t.get(s, path).value_status(Code::OK).await
}

#[tokio::test]
async fn new_deployment_is_pending_and_records_its_inputs() {
    let s = TestServer::new().await;
    let t = s.tenant().await;
    let icon = s.upload_file(&t, b"icon bytes").await;
    let domain = s.put_secret(&t, "domain", "acme.example").await;
    let mut config = config_json(&t);
    config["tenant"]["icon"] = file_ref(&icon);
    config["tenant"]["domain"] = secret_ref(&domain.name, domain.version);

    let created: Deployment = try_create(&s, &t, &config).await.created().json();
    assert_eq!(created.version.get(), 1);
    assert_eq!(created.status, Status::Pending);
    assert!(!created.active && created.base.is_none());
    assert_eq!(created.message.as_deref(), Some("change"));
    assert_eq!(created.created_by, owner(&t));
    let d = detail(&s, &t, 1).await;
    assert_eq!(d.secrets, [domain.reference()]);
    assert_eq!(d.files, [icon]);
    assert_eq!(active(&s, &t).await, None);
    let stored: Value = t.get(&s, path(&t, "1/config")).json_status(Code::OK).await;
    assert_eq!(stored["tenant"]["icon"], config["tenant"]["icon"]);
    assert_eq!(stored["tenant"]["domain"], config["tenant"]["domain"]);
}

#[tokio::test]
async fn configuration_for_another_tenant_is_rejected() {
    let s = TestServer::new().await;
    let acme = s.tenant_named("Acme").await;
    let globex = s.tenant_named("Globex").await;
    let problem = try_create(&s, &acme, &config_json(&globex))
        .await
        .assert_error(Code::UNPROCESSABLE_ENTITY, "invalid-config")
        .json_value();
    assert_eq!(problem["issues"][0]["code"], "tenant-mismatch");

    // A configuration that does not name its tenant yet is accepted.
    let mut unlinked = config_json(&acme);
    unlinked["tenant"].as_object_mut().unwrap().remove("id");
    try_create(&s, &acme, &unlinked).await.created();
}

#[tokio::test]
async fn tenant_name_in_configuration_must_not_be_blank() {
    let s = TestServer::new().await;
    let t = s.tenant().await;
    let mut config = config_json(&t);
    config["tenant"]["name"] = json!("   ");
    let problem = try_create(&s, &t, &config)
        .await
        .assert_error(Code::UNPROCESSABLE_ENTITY, "invalid-config")
        .json_value();
    assert_eq!(problem["issues"][0]["pointer"], "/tenant/name");
}

#[tokio::test]
async fn account_emails_must_be_valid_literals() {
    let s = TestServer::new().await;
    let t = s.tenant().await;
    let secret = s.put_secret(&t, "email", "admin@example.test").await;
    let mut invalid = config_json(&t);
    invalid["accounts"] = json!([
        { "email": t.owner.as_str() },
        { "email": "not-an-email" },
        { "email": secret_ref(&secret.name, 1) },
    ]);
    let problem = try_create(&s, &t, &invalid)
        .await
        .assert_error(Code::UNPROCESSABLE_ENTITY, "invalid-config")
        .json_value();
    let pointers: Vec<&str> = problem["issues"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|i| i["code"] == "invalid-account")
        .map(|i| i["pointer"].as_str().unwrap())
        .collect();
    assert_eq!(pointers, ["/accounts/1/email", "/accounts/2/email"]);
}

#[tokio::test]
async fn referenced_files_must_be_uploaded_to_this_tenant() {
    let s = TestServer::new().await;
    let acme = s.tenant_named("Acme").await;
    let globex = s.tenant_named("Globex").await;
    let icon = s.upload_file(&acme, b"acme icon").await;
    let mut config = config_json(&globex);
    config["tenant"]["icon"] = file_ref(&icon);
    let problem = try_create(&s, &globex, &config)
        .await
        .assert_error(Code::UNPROCESSABLE_ENTITY, "missing-files")
        .json_value();
    assert_eq!(problem["issues"][0]["code"], "missing-file");
    s.upload_file(&globex, b"acme icon").await;
    try_create(&s, &globex, &config).await.created();
}

#[tokio::test]
async fn approving_makes_the_deployment_active() {
    let s = TestServer::new().await;
    let t = s.tenant().await;
    s.create_deployment(&t, &config_json(&t)).await;
    let approved: Deployment = try_approve(&s, &t, 1, false).await.ok().json();
    assert_eq!(approved.status, Status::Approved);
    assert!(approved.active);
    assert_eq!(approved.approved_by, Some(owner(&t)));
    assert_eq!(active(&s, &t).await, Some(1));
    // Approving again conflicts, even with force.
    for force in [false, true] {
        try_approve(&s, &t, 1, force)
            .await
            .assert_error(Code::CONFLICT, "not-pending");
    }
    // The next deployment is based on the active one.
    let next = s.create_deployment(&t, &config_json(&t)).await;
    assert_eq!(next.base.map(|v| v.get()), Some(1));
}

#[tokio::test]
async fn approve_requires_force_when_the_active_deployment_changed_since_creation() {
    let s = TestServer::new().await;
    let t = s.tenant().await;
    let config = config_json(&t);
    let first = s.create_deployment(&t, &config).await;
    let second = s.create_deployment(&t, &config).await;
    s.approve_deployment(&t, &first, false).await;
    let problem = try_approve(&s, &t, second.version.get(), false)
        .await
        .assert_error(Code::CONFLICT, "unacknowledged-warnings")
        .json_value();
    assert_eq!(problem["issues"][0]["code"], "stale-base");
    assert_eq!(active(&s, &t).await, Some(1));
    assert_eq!(detail(&s, &t, 2).await.deployment.status, Status::Pending);

    let forced = s.approve_deployment(&t, &second, true).await;
    assert!(forced.active);
    assert_eq!(forced.warnings[0].code, "stale-base");
    assert_eq!(active(&s, &t).await, Some(2));
    assert_eq!(detail(&s, &t, 2).await.deployment.warnings, forced.warnings);
}

#[tokio::test]
async fn only_approved_deployments_can_be_promoted() {
    let s = TestServer::new().await;
    let t = s.tenant().await;
    s.create_deployment(&t, &config_json(&t)).await;
    try_promote(&s, &t, 1)
        .await
        .assert_error(Code::CONFLICT, "not-approved");
    assert_eq!(active(&s, &t).await, None);
}

#[tokio::test]
async fn promoting_an_earlier_deployment_rolls_back_to_it() {
    let s = TestServer::new().await;
    let t = s.tenant().await;
    let mut first = config_json(&t);
    first["tenant"]["name"] = json!("First");
    s.deploy(&t, &first).await;
    s.deploy(&t, &config_json(&t)).await;
    assert_eq!(active(&s, &t).await, Some(2));

    let promoted: Deployment = try_promote(&s, &t, 1).await.ok().json();
    assert!(promoted.active);
    assert_eq!(active(&s, &t).await, Some(1));
    let list = list(&s, &t, "").await;
    assert_eq!(list["active"], 1);
    let flags: Vec<(u64, bool)> = list["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| {
            (
                i["version"].as_u64().unwrap(),
                i["active"].as_bool().unwrap(),
            )
        })
        .collect();
    assert_eq!(flags, [(2, false), (1, true)]);

    // Promoting the active deployment again is harmless.
    try_promote(&s, &t, 1).await.ok();
    assert_eq!(active(&s, &t).await, Some(1));
}

#[tokio::test]
async fn accounts_in_the_active_deployment_control_access() {
    let s = TestServer::new().await;
    let t = s.tenant().await;
    let admin = Email::parse("admin@example.test").unwrap();
    let token = s.token_for(&admin, &mttx_testkit::all_scopes()).await;
    let tenant_path = t.path("");
    let status = || async { s.get(&tenant_path).bearer(&token).send().await.status };
    assert_eq!(status().await, Code::NOT_FOUND);

    // Emails in configuration match regardless of case.
    s.deploy(
        &t,
        &with_accounts(&t, &[t.owner.as_str(), "Admin@Example.TEST"]),
    )
    .await;
    assert_eq!(status().await, Code::OK);
    s.deploy(&t, &with_accounts(&t, &[t.owner.as_str()])).await;
    assert_eq!(status().await, Code::NOT_FOUND);

    // Rolling back restores the accounts of the earlier deployment.
    try_promote(&s, &t, 1).await.ok();
    assert_eq!(status().await, Code::OK);
}

#[tokio::test]
async fn pending_deployments_do_not_change_access() {
    let s = TestServer::new().await;
    let t = s.tenant().await;
    let admin = Email::parse("pending-admin@example.test").unwrap();
    let token = s.token_for(&admin, &mttx_testkit::all_scopes()).await;
    s.create_deployment(&t, &with_accounts(&t, &[admin.as_str()]))
        .await;
    t.get(&s, t.path("")).status(Code::OK).await;
    s.get(t.path(""))
        .bearer(&token)
        .status(Code::NOT_FOUND)
        .await;
}

#[tokio::test]
async fn list_pages_through_deployments_newest_first() {
    let s = TestServer::new().await;
    let t = s.tenant().await;
    for _ in 0..5 {
        s.create_deployment(&t, &config_json(&t)).await;
    }
    let mut pages = Vec::new();
    let mut cursor: Option<u64> = None;
    loop {
        let query = cursor.map_or("limit=2".to_owned(), |c| format!("limit=2&cursor={c}"));
        let page = list(&s, &t, &query).await;
        let versions: Vec<u64> = page["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|i| i["version"].as_u64().unwrap())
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
    let s = TestServer::new().await;
    let t = s.tenant().await;
    for _ in 0..2 {
        s.create_deployment(&t, &config_json(&t)).await;
    }
    let zero = list(&s, &t, "limit=0").await;
    assert_eq!(zero["items"].as_array().unwrap().len(), 1);
    assert_eq!(zero["next_cursor"], 2);
    let exact = list(&s, &t, "limit=2").await;
    assert_eq!(exact["items"].as_array().unwrap().len(), 2);
    assert!(exact["next_cursor"].is_null());
    let huge = list(&s, &t, "limit=4294967295").await;
    assert_eq!(huge["items"].as_array().unwrap().len(), 2);
    let past = list(&s, &t, "cursor=1").await;
    assert!(past["items"].as_array().unwrap().is_empty());
}

#[tokio::test]
async fn unknown_deployments_are_not_found() {
    let s = TestServer::new().await;
    let t = s.tenant().await;
    s.create_deployment(&t, &config_json(&t)).await;
    for p in ["2", "2/config"] {
        t.get(&s, path(&t, p))
            .error(Code::NOT_FOUND, "deployment-not-found")
            .await;
    }
    try_approve(&s, &t, 2, true)
        .await
        .assert_error(Code::NOT_FOUND, "deployment-not-found");
    try_promote(&s, &t, 2)
        .await
        .assert_error(Code::NOT_FOUND, "deployment-not-found");
    let zero = t.get(&s, path(&t, "0")).send().await;
    assert!(zero.status.is_client_error(), "{}", zero.status);
}

#[tokio::test]
async fn deployments_are_isolated_between_tenants() {
    let s = TestServer::new().await;
    let acme = s.tenant_named("Acme").await;
    let globex = s.tenant_named("Globex").await;
    s.create_deployment(&acme, &config_json(&acme)).await;

    // Globex's token cannot reach Acme's deployment through either tenant.
    let paths = [
        path(&acme, "1"),
        path(&acme, "1/config"),
        path(&globex, "1"),
    ];
    for p in paths {
        s.get(&p)
            .bearer(&globex.token)
            .status(Code::NOT_FOUND)
            .await;
    }
    s.post(path(&acme, "1/approve"))
        .bearer(&globex.token)
        .json(&json!({}))
        .status(Code::NOT_FOUND)
        .await;

    // Versions are numbered per tenant.
    let first = s.create_deployment(&globex, &config_json(&globex)).await;
    assert_eq!(first.version.get(), 1);
}

#[tokio::test]
async fn each_step_needs_its_own_scope() {
    let s = TestServer::new().await;
    let t = s.tenant().await;
    let reader = s.token_for(&t.owner, "deployments:read").await;
    let writer = s.token_for(&t.owner, "deployments:write").await;
    let approver = s.token_for(&t.owner, "deployments:approve").await;
    let config = config_json(&t);
    let create = |token: &str| {
        s.post(path(&t, ""))
            .bearer(token)
            .json(&json!({ "config": &config }))
            .send()
    };
    create(&reader).await.assert_status(Code::FORBIDDEN);
    create(&writer).await.created();
    let approve = |token: &str| {
        s.post(path(&t, "1/approve"))
            .bearer(token)
            .json(&json!({}))
            .send()
    };
    for token in [&reader, &writer] {
        approve(token).await.assert_status(Code::FORBIDDEN);
    }
    approve(&approver).await.ok();
    s.post(path(&t, "1/promote"))
        .bearer(&approver)
        .status(Code::FORBIDDEN)
        .await;
}
