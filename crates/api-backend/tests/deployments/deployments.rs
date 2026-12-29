#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::disallowed_macros,
    reason = "test code reads the wall clock and OS randomness"
)]
//! Creating, approving and listing deployments. Approval is the only way a deployment becomes active.

#![allow(clippy::unwrap_used)]

use android_dm_policy::ManagementMode;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use mttx_api::DeploymentUploads;
use mttx_api_backend::deploy::{apple_deploy, windows_deploy};
use mttx_depot::ObjectKind;
use mttx_depot::Page;
use mttx_domain::{Deployment, DeploymentDetail, DeploymentId, DeploymentState, Email};
use mttx_source::SourceFile;
use mttx_testkit::{
    StatusCode, TestResponse, TestResponseExt as _, TestServer, TestTenant, android_config,
    android_policy, file_ref, minimal_config, secret_ref, unique_email,
};
use serde_json::{Value, json};

fn deployments_path(tenant: &TestTenant) -> String {
    format!("/api/v1/tenants/{}/deployments", tenant.id)
}

fn base_config(tenant: &TestTenant) -> Value {
    serde_json::to_value(minimal_config(&tenant.id, &tenant.owner)).expect("configuration JSON")
}

/// Deploys the owner's configuration with custom `roles` and one access entry
/// per `(email, role)` grant, and returns the configuration that was deployed.
async fn deploy_with_roles(
    server: &TestServer,
    tenant: &TestTenant,
    roles: Value,
    grants: &[(&Email, &str)],
) -> Value {
    let mut config = base_config(tenant);
    config["tenant"]["roles"] = roles;
    let access = config["tenant"]["access"].as_array_mut().unwrap();
    for (email, role) in grants {
        access.push(json!({ "provider": "mattrax", "email": email.as_str(), "role": role }));
    }
    server.deploy(tenant, &config).await;
    config
}

async fn try_create(server: &TestServer, tenant: &TestTenant, config: &Value) -> TestResponse {
    server
        .post_as(deployments_path(tenant), &tenant.token)
        .json(json!({ "config": config, "message": "change" }))
        .send()
        .await
}

async fn try_approve(
    server: &TestServer,
    tenant: &TestTenant,
    deployment: &DeploymentId,
    force: bool,
) -> TestResponse {
    server
        .post_as(
            format!("{}/{deployment}/approve", deployments_path(tenant)),
            &tenant.token,
        )
        .json(json!({ "force": force }))
        .send()
        .await
}

async fn try_activate(
    server: &TestServer,
    tenant: &TestTenant,
    deployment: &DeploymentId,
) -> TestResponse {
    try_approve(server, tenant, deployment, false).await
}

async fn get_detail(
    server: &TestServer,
    tenant: &TestTenant,
    deployment: &DeploymentId,
) -> DeploymentDetail {
    server
        .get_as(
            format!("{}/{deployment}", deployments_path(tenant)),
            &tenant.token,
        )
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json()
}

async fn active_deployment(server: &TestServer, tenant: &TestTenant) -> Option<DeploymentId> {
    let view = server
        .get_as(format!("/api/v1/tenants/{}", tenant.id), &tenant.token)
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json_value();
    view["active_deployment"]
        .as_str()
        .map(|id| DeploymentId::parse(id).expect("active deployment ID"))
}

async fn list_page(server: &TestServer, tenant: &TestTenant, query: &str) -> Value {
    server
        .get_as(
            format!("{}?{query}", deployments_path(tenant)),
            &tenant.token,
        )
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json_value()
}

#[tokio::test]
async fn new_deployment_is_pending_and_records_its_inputs() {
    let server = TestServer::new().await;
    let tenant = server.tenant().await;
    let icon = server.stage_file(&tenant, b"icon bytes");
    let email = server
        .create_secret_version(&tenant, "support-email", "help@acme.example")
        .await;
    let mut config = base_config(&tenant);
    config["tenant"]["icon"] = file_ref(&icon);
    config["tenant"]["support"] = json!({
        "name": "Help",
        "email": secret_ref(&email.name, email.version.get()),
    });

    let genesis = active_deployment(&server, &tenant).await;
    let draft: DeploymentUploads = server
        .post_as(deployments_path(&tenant), &tenant.token)
        .json(json!({ "config": config, "message": "change" }))
        .send()
        .await
        .assert_status(StatusCode::CREATED)
        .json();
    server.upload_targets(&tenant, &draft.uploads).await;
    let created: Deployment = server.commit_deployment(&tenant, &draft.id).await;

    assert_eq!(created.state, DeploymentState::Pending);
    assert_eq!(created.base, genesis);
    assert_eq!(created.message.as_deref(), Some("change"));
    assert_eq!(created.created_by.email.as_ref(), Some(&tenant.owner));
    let detail = get_detail(&server, &tenant, &created.id).await;
    assert_eq!(detail.secrets, [email.reference()]);
    assert_eq!(detail.files, [icon]);
    assert_eq!(active_deployment(&server, &tenant).await, genesis);

    let stored: Value = server
        .get_as(
            format!("{}/{}/config", deployments_path(&tenant), created.id),
            &tenant.token,
        )
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json_value();
    assert_eq!(stored["tenant"]["icon"], config["tenant"]["icon"]);
    assert_eq!(stored["tenant"]["support"], config["tenant"]["support"]);
}

#[tokio::test]
async fn configuration_for_another_tenant_is_rejected() {
    let server = TestServer::new().await;
    let acme = server.tenant_named("Acme").await;
    let globex = server.tenant_named("Globex").await;

    let problem = try_create(&server, &acme, &base_config(&globex))
        .await
        .assert_error(StatusCode::UNPROCESSABLE_ENTITY, "invalid-config")
        .json_value();
    assert_eq!(problem["issues"][0]["code"], "tenant-mismatch");

    let mut unlinked = base_config(&acme);
    unlinked["tenant"].as_object_mut().unwrap().remove("id");
    try_create(&server, &acme, &unlinked)
        .await
        .assert_status(StatusCode::CREATED);
}

#[tokio::test]
async fn tenant_name_in_configuration_must_not_be_blank() {
    let server = TestServer::new().await;
    let tenant = server.tenant().await;
    let mut config = base_config(&tenant);
    config["tenant"]["name"] = json!("   ");

    let problem = try_create(&server, &tenant, &config)
        .await
        .assert_error(StatusCode::UNPROCESSABLE_ENTITY, "invalid-config")
        .json_value();
    assert_eq!(problem["issues"][0]["code"], "missing-name");
    assert_eq!(problem["issues"][0]["pointer"], "/tenant/name");
}

#[tokio::test]
async fn access_entries_must_narrow_the_people_they_grant() {
    let server = TestServer::new().await;
    let tenant = server.tenant().await;
    let mut config = base_config(&tenant);
    config["tenant"]["access"]
        .as_array_mut()
        .unwrap()
        .push(json!({ "provider": "mattrax", "role": "administrator" }));

    let problem = try_create(&server, &tenant, &config)
        .await
        .assert_error(StatusCode::UNPROCESSABLE_ENTITY, "invalid-config")
        .json_value();
    let pointers: Vec<&str> = problem["issues"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|issue| issue["code"] == "access-not-narrowed")
        .map(|issue| issue["pointer"].as_str().unwrap())
        .collect();
    assert_eq!(pointers, ["/tenant/access/1"]);
}

#[tokio::test]
async fn referenced_files_must_be_uploaded_to_this_tenant() {
    let server = TestServer::new().await;
    let acme = server.tenant_named("Acme").await;
    let globex = server.tenant_named("Globex").await;
    let icon = server.stage_file(&acme, b"acme icon");

    let mut config = base_config(&globex);
    config["tenant"]["icon"] = file_ref(&icon);
    let draft = server.create_draft(&globex, &config).await;
    assert_eq!(draft.uploads.len(), 1);
    let problem = server
        .post_as(
            deployments_path(&globex) + &format!("/{}/commit", draft.id),
            &globex.token,
        )
        .send()
        .await
        .assert_error(StatusCode::UNPROCESSABLE_ENTITY, "missing-files")
        .json_value();
    assert_eq!(problem["issues"][0]["code"], "missing-file");

    server.stage_file(&globex, b"acme icon");
    server.upload_targets(&globex, &draft.uploads).await;
    server.commit_deployment(&globex, &draft.id).await;
}

#[tokio::test]
async fn approving_makes_the_deployment_active() {
    let server = TestServer::new().await;
    let tenant = server.tenant().await;
    let created = server
        .create_deployment(&tenant, &base_config(&tenant))
        .await;

    let approved: Deployment = try_approve(&server, &tenant, &created.id, false)
        .await
        .assert_status(StatusCode::OK)
        .json();

    assert_eq!(approved.state, DeploymentState::Active);
    assert_eq!(
        approved
            .activations
            .last()
            .and_then(|activation| activation.actor.email.as_ref()),
        Some(&tenant.owner)
    );
    assert_eq!(
        active_deployment(&server, &tenant).await,
        Some(created.id.clone())
    );
    let next = server
        .create_deployment(&tenant, &base_config(&tenant))
        .await;
    assert_eq!(next.base, Some(created.id.clone()));
}

#[tokio::test]
async fn approving_twice_conflicts() {
    let server = TestServer::new().await;
    let tenant = server.tenant().await;
    let deployed = server.deploy(&tenant, &base_config(&tenant)).await;

    for force in [false, true] {
        try_approve(&server, &tenant, &deployed.id, force)
            .await
            .assert_error(StatusCode::CONFLICT, "already-active");
    }
}

#[tokio::test]
async fn approve_requires_force_when_the_active_deployment_changed_since_creation() {
    let server = TestServer::new().await;
    let tenant = server.tenant().await;
    let first = server
        .create_deployment(&tenant, &base_config(&tenant))
        .await;
    let second = server
        .create_deployment(&tenant, &base_config(&tenant))
        .await;
    server.approve_deployment(&tenant, &first, false).await;

    let problem = try_approve(&server, &tenant, &second.id, false)
        .await
        .assert_error(StatusCode::CONFLICT, "unacknowledged-warnings")
        .json_value();
    assert_eq!(problem["issues"][0]["code"], "stale-base");
    assert_eq!(
        active_deployment(&server, &tenant).await,
        Some(first.id.clone())
    );
    assert_eq!(
        get_detail(&server, &tenant, &second.id)
            .await
            .deployment
            .state,
        DeploymentState::Pending
    );

    let forced = server.approve_deployment(&tenant, &second, true).await;
    assert_eq!(forced.state, DeploymentState::Active);
    assert_eq!(
        active_deployment(&server, &tenant).await,
        Some(second.id.clone())
    );
}

#[tokio::test]
async fn a_warning_is_recorded_and_approval_needs_force_to_acknowledge_it() {
    let server = TestServer::new().await;
    let tenant = server.tenant().await;
    let before = active_deployment(&server, &tenant).await;
    let mut config = base_config(&tenant);
    config["tenant"]["roles"] = json!({ "helpdesk": ["devices:read"] });
    let created = server.create_deployment(&tenant, &config).await;
    assert_eq!(
        created
            .warnings
            .iter()
            .map(|issue| issue.code.as_ref())
            .collect::<Vec<_>>(),
        ["unused-role"]
    );
    assert_eq!(
        get_detail(&server, &tenant, &created.id)
            .await
            .deployment
            .warnings,
        created.warnings
    );

    let problem = try_approve(&server, &tenant, &created.id, false)
        .await
        .assert_error(StatusCode::CONFLICT, "unacknowledged-warnings")
        .json_value();
    assert_eq!(problem["issues"][0]["code"], "unused-role");
    assert_eq!(active_deployment(&server, &tenant).await, before);

    let forced = server.approve_deployment(&tenant, &created, true).await;
    assert_eq!(forced.state, DeploymentState::Active);
    assert_eq!(
        active_deployment(&server, &tenant).await,
        Some(created.id.clone())
    );
}

#[tokio::test]
async fn promoting_an_earlier_deployment_rolls_back_to_it() {
    let server = TestServer::new().await;
    let tenant = server.tenant().await;
    let genesis = active_deployment(&server, &tenant)
        .await
        .expect("genesis deployment");
    let mut first_config = base_config(&tenant);
    first_config["tenant"]["name"] = json!("First");
    let earlier = server.deploy(&tenant, &first_config).await;
    let later = server.deploy(&tenant, &base_config(&tenant)).await;
    assert_eq!(
        active_deployment(&server, &tenant).await,
        Some(later.id.clone())
    );

    let rolled_back: Deployment = try_activate(&server, &tenant, &earlier.id)
        .await
        .assert_status(StatusCode::OK)
        .json();

    assert_eq!(rolled_back.state, DeploymentState::Active);
    assert_eq!(
        active_deployment(&server, &tenant).await,
        Some(earlier.id.clone())
    );
    let list = server
        .get_as(deployments_path(&tenant), &tenant.token)
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json_value();
    let statuses: Vec<(String, String)> = list["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| {
            (
                item["id"].as_str().unwrap().to_owned(),
                item["state"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    assert_eq!(
        statuses,
        [
            (later.id.to_string(), "superseded".to_owned()),
            (earlier.id.to_string(), "active".to_owned()),
            (genesis.to_string(), "superseded".to_owned()),
        ]
    );

    try_activate(&server, &tenant, &earlier.id)
        .await
        .assert_error(StatusCode::CONFLICT, "already-active");
    assert_eq!(
        active_deployment(&server, &tenant).await,
        Some(earlier.id.clone())
    );
}

#[tokio::test]
async fn access_entries_in_the_active_deployment_control_access() {
    let server = TestServer::new().await;
    let tenant = server.tenant().await;
    let admin = unique_email("admin");
    let admin_token = server.session_for(&admin).await;
    let tenant_path = format!("/api/v1/tenants/{}", tenant.id);

    server
        .get_as(&tenant_path, &admin_token)
        .send()
        .await
        .assert_error(StatusCode::FORBIDDEN, "no-access");

    let mut granted = base_config(&tenant);
    granted["tenant"]["access"]
        .as_array_mut()
        .unwrap()
        .push(json!({ "provider": "mattrax", "email": admin.as_str(), "role": "administrator" }));
    let granted = server.deploy(&tenant, &granted).await;
    server
        .get_as(&tenant_path, &admin_token)
        .send()
        .await
        .assert_status(StatusCode::OK);

    let removal = server
        .create_deployment(&tenant, &base_config(&tenant))
        .await;
    server.approve_deployment(&tenant, &removal, false).await;
    server
        .get_as(&tenant_path, &admin_token)
        .send()
        .await
        .assert_error(StatusCode::FORBIDDEN, "no-access");

    try_activate(&server, &tenant, &granted.id)
        .await
        .assert_status(StatusCode::OK);
    server
        .get_as(&tenant_path, &admin_token)
        .send()
        .await
        .assert_status(StatusCode::OK);
}

#[tokio::test]
async fn pending_deployments_do_not_change_access() {
    let server = TestServer::new().await;
    let tenant = server.tenant().await;
    let admin = unique_email("pending-admin");
    let admin_token = server.session_for(&admin).await;

    let mut pending = base_config(&tenant);
    pending["tenant"]["access"]
        .as_array_mut()
        .unwrap()
        .push(json!({ "provider": "mattrax", "email": admin.as_str(), "role": "administrator" }));
    server.create_deployment(&tenant, &pending).await;

    server
        .get_as(format!("/api/v1/tenants/{}", tenant.id), &tenant.token)
        .send()
        .await
        .assert_status(StatusCode::OK);
    server
        .get_as(format!("/api/v1/tenants/{}", tenant.id), &admin_token)
        .send()
        .await
        .assert_error(StatusCode::FORBIDDEN, "no-access");
}

#[tokio::test]
async fn list_pages_through_deployments_newest_first() {
    let server = TestServer::new().await;
    let tenant = server.tenant().await;
    let genesis = active_deployment(&server, &tenant)
        .await
        .expect("genesis deployment");
    let mut ids = vec![genesis];
    for _ in 0..5 {
        ids.push(
            server
                .create_deployment(&tenant, &base_config(&tenant))
                .await
                .id,
        );
    }

    let mut pages = Vec::new();
    let mut cursor: Option<String> = None;
    loop {
        let query = match cursor {
            Some(cursor) => format!("limit=2&cursor={cursor}"),
            None => "limit=2".to_owned(),
        };
        let page = list_page(&server, &tenant, &query).await;
        let page_ids: Vec<String> = page["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item["id"].as_str().unwrap().to_owned())
            .collect();
        pages.push(page_ids);
        cursor = page["next_cursor"].as_str().map(str::to_owned);
        if cursor.is_none() {
            break;
        }
    }
    let newest_first: Vec<String> = ids.iter().rev().map(ToString::to_string).collect();
    let expected: Vec<Vec<String>> = newest_first.chunks(2).map(<[String]>::to_vec).collect();
    assert_eq!(pages, expected);
}

#[tokio::test]
async fn list_limit_is_clamped_and_exact_pages_have_no_next_cursor() {
    let server = TestServer::new().await;
    let tenant = server.tenant().await;
    server
        .create_deployment(&tenant, &base_config(&tenant))
        .await;

    let zero = list_page(&server, &tenant, "limit=0").await;
    assert_eq!(zero["items"].as_array().unwrap().len(), 1);
    assert_eq!(zero["next_cursor"], zero["items"][0]["id"]);
    let exact = list_page(&server, &tenant, "limit=2").await;
    assert_eq!(exact["items"].as_array().unwrap().len(), 2);
    assert!(exact["next_cursor"].is_null());
    let huge = list_page(&server, &tenant, "limit=4294967295").await;
    assert_eq!(huge["items"].as_array().unwrap().len(), 2);
    let past_the_end = list_page(&server, &tenant, "cursor=dpl_00000000000000000000000000").await;
    assert!(past_the_end["items"].as_array().unwrap().is_empty());
}

#[tokio::test]
async fn unknown_deployments_are_not_found() {
    let server = TestServer::new().await;
    let tenant = server.tenant().await;
    server
        .create_deployment(&tenant, &base_config(&tenant))
        .await;

    let missing = DeploymentId::from_label("dpl_missing");
    for path in [format!("{missing}"), format!("{missing}/config")] {
        server
            .get_as(
                format!("{}/{path}", deployments_path(&tenant)),
                &tenant.token,
            )
            .send()
            .await
            .assert_error(StatusCode::NOT_FOUND, "deployment-not-found");
    }
    try_approve(
        &server,
        &tenant,
        &DeploymentId::from_label("dpl_unknown"),
        true,
    )
    .await
    .assert_error(StatusCode::NOT_FOUND, "deployment-not-found");
    try_activate(&server, &tenant, &DeploymentId::from_label("dpl_unknown"))
        .await
        .assert_error(StatusCode::NOT_FOUND, "deployment-not-found");
    let zero = server
        .get_as(format!("{}/0", deployments_path(&tenant)), &tenant.token)
        .send()
        .await;
    assert!(zero.status.is_client_error(), "{}", zero.status);
}

#[tokio::test]
async fn deployments_are_isolated_between_tenants() {
    let server = TestServer::new().await;
    let acme = server.tenant_named("Acme").await;
    let globex = server.tenant_named("Globex").await;
    let deployed = server.create_deployment(&acme, &base_config(&acme)).await;

    for path in [
        format!("/api/v1/tenants/{}/deployments/{}", acme.id, deployed.id),
        format!(
            "/api/v1/tenants/{}/deployments/{}/config",
            acme.id, deployed.id
        ),
    ] {
        server
            .get_as(&path, &globex.token)
            .send()
            .await
            .assert_error(StatusCode::FORBIDDEN, "no-access");
    }
    server
        .post_as(
            format!(
                "/api/v1/tenants/{}/deployments/{}/approve",
                acme.id,
                DeploymentId::from_label("dpl_missing")
            ),
            &globex.token,
        )
        .json(json!({}))
        .send()
        .await
        .assert_error(StatusCode::FORBIDDEN, "no-access");

    let genesis = active_deployment(&server, &globex).await;
    let first_globex = server
        .create_deployment(&globex, &base_config(&globex))
        .await;
    assert_eq!(first_globex.base, genesis);
}

#[tokio::test]
async fn each_step_needs_its_own_permission() {
    let server = TestServer::new().await;
    let tenant = server.tenant().await;
    let reader = unique_email("reader");
    let writer = unique_email("writer");
    let approver = unique_email("approver");
    let config = deploy_with_roles(
        &server,
        &tenant,
        json!({
            "reader": ["deployments:read"],
            "writer": ["deployments:write"],
            "approver": ["deployments:approve"],
        }),
        &[
            (&reader, "reader"),
            (&writer, "writer"),
            (&approver, "approver"),
        ],
    )
    .await;
    let reader_token = server.session_for(&reader).await;
    let writer_token = server.session_for(&writer).await;
    let approver_token = server.session_for(&approver).await;
    let approve =
        |deployment: &DeploymentId| format!("{}/{deployment}/approve", deployments_path(&tenant));

    server
        .get_as(deployments_path(&tenant), &reader_token)
        .send()
        .await
        .assert_status(StatusCode::OK);
    server
        .post_as(deployments_path(&tenant), &reader_token)
        .json(json!({ "config": config }))
        .send()
        .await
        .assert_error(StatusCode::FORBIDDEN, "insufficient-permission");

    let previous = active_deployment(&server, &tenant)
        .await
        .expect("active deployment");
    let draft: DeploymentUploads = server
        .post_as(deployments_path(&tenant), &writer_token)
        .json(json!({ "config": config }))
        .send()
        .await
        .assert_status(StatusCode::CREATED)
        .json();
    let pending: Deployment = server
        .post_as(
            format!("{}/{}/commit", deployments_path(&tenant), draft.id),
            &writer_token,
        )
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json();
    assert_eq!(pending.state, DeploymentState::Pending);

    for token in [&reader_token, &writer_token] {
        server
            .post_as(approve(&pending.id), token)
            .json(json!({}))
            .send()
            .await
            .assert_error(StatusCode::FORBIDDEN, "insufficient-permission");
    }
    server
        .post_as(approve(&pending.id), &approver_token)
        .json(json!({}))
        .send()
        .await
        .assert_status(StatusCode::OK);

    server
        .post_as(approve(&previous), &approver_token)
        .json(json!({}))
        .send()
        .await
        .assert_status(StatusCode::OK);
    server
        .post_as(approve(&previous), &reader_token)
        .json(json!({}))
        .send()
        .await
        .assert_error(StatusCode::FORBIDDEN, "insufficient-permission");
}

#[tokio::test]
async fn a_configuration_without_an_administrator_is_rejected() {
    let server = TestServer::new().await;
    let tenant = server.tenant().await;
    let mut config = base_config(&tenant);
    config["tenant"]["access"] = json!([]);
    try_create(&server, &tenant, &config)
        .await
        .assert_error(StatusCode::UNPROCESSABLE_ENTITY, "invalid-config");
}

#[tokio::test]
async fn approval_is_refused_when_the_configuration_cannot_be_loaded() {
    let server = TestServer::new().await;
    let tenant = server.tenant().await;
    let mut changed = base_config(&tenant);
    changed["tenant"]["name"] = json!("Changed");
    let genesis = active_deployment(&server, &tenant).await;
    let deployment = server.create_deployment(&tenant, &changed).await;
    let sha = server
        .depot()
        .deployment_config(&tenant.id, &deployment.id)
        .await
        .unwrap()
        .unwrap();
    server
        .state
        .store
        .storage
        .delete(&mttx_api_backend::deploy::keys::object_key(
            &tenant.id,
            ObjectKind::Config,
            &sha,
        ))
        .await
        .unwrap();
    try_approve(&server, &tenant, &deployment.id, false)
        .await
        .assert_status(StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(active_deployment(&server, &tenant).await, genesis);
}
#[tokio::test]
async fn an_approval_cannot_lock_its_approver_out_even_with_force() {
    let server = TestServer::new().await;
    let tenant = server.tenant().await;
    let other = unique_email("other");
    let mut config = base_config(&tenant);
    config["tenant"]["access"] =
        json!([{ "provider": "mattrax", "email": other.as_str(), "role": "administrator" }]);
    let genesis = active_deployment(&server, &tenant).await;
    let created = server.create_deployment(&tenant, &config).await;

    try_approve(&server, &tenant, &created.id, true)
        .await
        .assert_error(StatusCode::CONFLICT, "approver-locked-out");
    assert_eq!(active_deployment(&server, &tenant).await, genesis);
}

#[tokio::test]
async fn deployment_config_is_json_unless_yaml_is_accepted() {
    let server = TestServer::new().await;
    let tenant = server.tenant().await;
    let genesis = active_deployment(&server, &tenant)
        .await
        .expect("genesis deployment");
    let path = format!("{}/{genesis}/config", deployments_path(&tenant));

    let response = server
        .get_as(&path, &tenant.token)
        .send()
        .await
        .assert_status(StatusCode::OK);
    assert_eq!(response.header("content-type"), Some("application/json"));
    assert_eq!(
        response.json_value()["tenant"]["id"],
        json!(tenant.id.as_str())
    );
}

#[tokio::test]
async fn deployment_config_exports_as_yaml_without_tenant_identity_or_empty_values() {
    let server = TestServer::new().await;
    let tenant = server.apple_tenant().await.tenant;
    let deployment = active_deployment(&server, &tenant).await.unwrap();

    let response = server
        .get_as(
            format!("{}/{deployment}/config", deployments_path(&tenant)),
            &tenant.token,
        )
        .header("accept", "application/yaml")
        .send()
        .await
        .assert_status(StatusCode::OK);
    assert_eq!(response.header("content-type"), Some("application/yaml"));
    let yaml = response.text();

    assert!(yaml.contains("name: Acme"), "{yaml}");
    assert!(yaml.contains("  apple:\n    enrollment: {}"), "{yaml}");
    assert!(!yaml.contains(tenant.id.as_str()), "{yaml}");
    assert!(!yaml.contains("null"), "{yaml}");
}

#[tokio::test]
async fn a_deployment_whose_artefacts_cannot_be_stored_is_not_created() {
    let server = TestServer::builder()
        .refuse_puts_to("/android/")
        .build()
        .await;
    let tenant = server.tenant().await;
    let page = Page {
        limit: 50,
        cursor: None,
    };
    let before = server
        .depot()
        .deployment_list(
            &mttx_testkit::tenant_grant::<mttx_authz::DeploymentsRead>(&tenant.id),
            page.clone(),
        )
        .await
        .unwrap();

    let config = android_config(
        &tenant,
        ManagementMode::DeviceOwner,
        vec![android_policy(
            "policies/bluetooth.yaml",
            None,
            json!({ "bluetoothDisabled": true }),
        )],
    );
    let refusing = server.refusing_puts.as_ref().unwrap();
    refusing.arm(true);
    let response = try_create(&server, &tenant, &config).await;
    refusing.arm(false);

    response.assert_status(StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(
        server
            .depot()
            .deployment_list(
                &mttx_testkit::tenant_grant::<mttx_authz::DeploymentsRead>(&tenant.id),
                page.clone()
            )
            .await
            .unwrap(),
        before
    );
}

const DEFINITIONS_MANIFEST: &str = "format: 1\nname: test\nversion: 1.0.0\n";

const DEVICE_LOCK_DEFINITION: &str = "id: windows/policy-config-device-lock
kind: windows_csp
target: Policy/Config/DeviceLock
title: Device lock
availability:
  windows:
    introduced: \"10.0.10240\"
    editions: [pro, enterprise, education]
    scopes: [device]
settings:
  - key: MinDevicePasswordLength
    type: int
    title: Minimum password length
    min: 0
    max: 16
    default: 4
    windows:
      format: int
      access: [add, get, replace, delete]
";

const MISSPELLED_SETTING: &str =
    "scope: device\nsettings:\n  Policy/Config/DeviceLock/MinDevicePasswordLengthh: 6\n";

const KNOWN_SETTING: &str =
    "scope: device\nsettings:\n  Policy/Config/DeviceLock/MinDevicePasswordLength: 6\n";

const YAML_PROFILE: &str = "name: Restrictions\npayloads:\n  - type: com.apple.applicationaccess\n    settings:\n      allowCamera: false\n";

fn definitions_bundle() -> Vec<u8> {
    let loaded = mttx_definitions::load(vec![
        SourceFile::new("definitions.yaml", DEFINITIONS_MANIFEST),
        SourceFile::new("windows/device-lock.yaml", DEVICE_LOCK_DEFINITION),
    ]);
    let source = loaded.source.expect("the test definitions load");
    mttx_definitions::bundle(&source)
}

fn windows_policy(source: &str, yaml: &str, validate: bool) -> Value {
    json!({
        "source": source,
        "windows": { "bytes": STANDARD.encode(yaml) },
        "validate": validate,
    })
}

fn with_definitions(server: &TestServer, tenant: &TestTenant, config: &mut Value) {
    let bundle = server.stage_file(tenant, &definitions_bundle());
    config["definitions"] = json!([{
        "spec": { "github": "mattrax/configurations@1.0.0" },
        "bundle": file_ref(&bundle),
    }]);
}

#[tokio::test]
async fn lints_are_warnings_that_approval_needs_force_to_acknowledge() {
    let server = TestServer::new().await;
    let tenant = server.tenant().await;
    let mut config = base_config(&tenant);
    with_definitions(&server, &tenant, &mut config);
    config["policies"] = json!([windows_policy(
        "policies/lock.windows.yaml",
        MISSPELLED_SETTING,
        true
    )]);
    let created = server.create_deployment(&tenant, &config).await;
    assert_eq!(
        created
            .warnings
            .iter()
            .map(|issue| (issue.code.as_ref(), issue.pointer.as_str()))
            .collect::<Vec<_>>(),
        [("lint-unknown-key", "/policies/0")]
    );
    assert!(
        created.warnings[0]
            .message
            .starts_with("policies/lock.windows.yaml: ")
    );

    try_approve(&server, &tenant, &created.id, false)
        .await
        .assert_error(StatusCode::CONFLICT, "unacknowledged-warnings");
    let forced = server.approve_deployment(&tenant, &created, true).await;
    assert_eq!(forced.state, DeploymentState::Active);
}

#[tokio::test]
async fn an_unvalidated_policy_records_no_lints() {
    let server = TestServer::new().await;
    let tenant = server.tenant().await;
    let mut config = base_config(&tenant);
    with_definitions(&server, &tenant, &mut config);
    config["policies"] = json!([windows_policy(
        "policies/lock.windows.yaml",
        MISSPELLED_SETTING,
        false
    )]);
    let created = server.create_deployment(&tenant, &config).await;
    assert!(created.warnings.is_empty());
    server.approve_deployment(&tenant, &created, false).await;
}

#[tokio::test]
async fn a_windows_policy_is_stored_as_commands_in_the_deployment_bundle() {
    let server = TestServer::new().await;
    let tenant = server.tenant().await;
    let mut config = base_config(&tenant);
    config["policies"] = json!([windows_policy(
        "policies/lock.windows.yaml",
        KNOWN_SETTING,
        true
    )]);
    let created = server.create_deployment(&tenant, &config).await;

    let artefacts = server
        .state
        .store
        .depot
        .deployment_artefacts(&tenant.id, &created.id)
        .await
        .expect("artefacts read")
        .expect("the deployment exists");
    let bundle = windows_deploy::load_bundle(
        &server.state.deploy(),
        &tenant.id,
        artefacts.windows_bundle.as_ref(),
    )
    .await
    .expect("the Windows bundle loads");
    assert_eq!(bundle.policies.len(), 1);
    assert_eq!(bundle.policies[0].source, "policies/lock.windows.yaml");
    let commands = &bundle.policies[0].policy.commands;
    assert_eq!(commands.len(), 1);
    assert_eq!(
        commands[0].uri,
        "./Device/Vendor/MSFT/Policy/Config/DeviceLock/MinDevicePasswordLength"
    );
    assert_eq!(commands[0].value, "6");
}

#[tokio::test]
async fn an_apple_yaml_profile_is_compiled_and_deployed_as_a_profile() {
    let server = TestServer::builder().build().await;
    let apple = server.apple_tenant().await;
    let mut config = serde_json::to_value(&apple.config).expect("configuration JSON");
    config["policies"] = json!([{
        "source": "policies/apple/restrictions.apple.yaml",
        "kind": "yaml_profile",
        "content": { "bytes": STANDARD.encode(YAML_PROFILE) },
    }]);
    let created = server.create_deployment(&apple.tenant, &config).await;
    let approved = server
        .approve_deployment(&apple.tenant, &created, false)
        .await;
    assert_eq!(approved.state, DeploymentState::Active);

    let artefacts = server
        .state
        .store
        .depot
        .deployment_artefacts(&apple.tenant.id, &created.id)
        .await
        .expect("artefacts read")
        .expect("the deployment exists");
    let bundle = apple_deploy::load_bundle(
        &server.state.deploy(),
        &apple.tenant.id,
        artefacts.apple_bundle.as_ref(),
    )
    .await
    .expect("the Apple bundle loads");
    assert_eq!(bundle.policies.len(), 1);
    assert_eq!(
        bundle.policies[0].kind,
        apple_dm_policy::ApplePolicyKind::Profile
    );
    assert_eq!(
        bundle.policies[0].declaration.ty,
        "com.apple.configuration.legacy"
    );
}

#[tokio::test]
async fn a_cached_catalogue_serves_only_tenants_that_store_its_bundle() {
    let server = TestServer::new().await;
    let owner = server.tenant().await;
    let mut config = base_config(&owner);
    with_definitions(&server, &owner, &mut config);
    config["policies"] = json!([windows_policy(
        "policies/lock.windows.yaml",
        KNOWN_SETTING,
        true
    )]);
    server.deploy(&owner, &config).await;

    let other = server.tenant_named("Globex").await;
    let mut other_config = base_config(&other);
    with_definitions(&server, &other, &mut other_config);
    other_config["policies"] = json!([windows_policy(
        "policies/lock.windows.yaml",
        KNOWN_SETTING,
        true
    )]);
    let draft = server.create_draft(&other, &other_config).await;
    assert_eq!(draft.uploads.len(), 1);
    let problem = server
        .post_as(
            deployments_path(&other) + &format!("/{}/commit", draft.id),
            &other.token,
        )
        .send()
        .await
        .assert_error(StatusCode::UNPROCESSABLE_ENTITY, "missing-files")
        .json_value();
    assert_eq!(problem["issues"][0]["code"], "missing-file");

    server.upload_targets(&other, &draft.uploads).await;
    let bundle = definitions_bundle();
    let sha = mttx_domain::Sha256::from_bytes(&bundle);
    let stored = mttx_api_backend::deploy::keys::object_key(&other.id, ObjectKind::File, &sha);
    server
        .state
        .store
        .storage
        .put(&stored, &vec![0; bundle.len()])
        .await
        .unwrap();
    server.commit_deployment(&other, &draft.id).await;
}
