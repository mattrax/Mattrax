#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::disallowed_macros,
    reason = "test code reads the wall clock and OS randomness"
)]
#![allow(clippy::unwrap_used)]
//! The enrollment options a signed-in caller reads for a tenant: only callers
//! who may enroll devices in it see them.

use android_dm_policy::ManagementMode;
use mttx_domain::Email;
use mttx_testkit::{
    StatusCode, TestResponseExt, TestServer, TestTenant, android_config, camera_policy,
    unique_email,
};
use serde_json::{Value, json};

/// Deploys an Android tenant with `roles` as its custom roles and each
/// `(member, role)` granted in its access rules, besides the owner.
async fn deploy_members(
    server: &TestServer,
    tenant: &TestTenant,
    roles: Value,
    members: &[(&Email, &str)],
) {
    let mut config = android_config(tenant, ManagementMode::DeviceOwner, vec![camera_policy()]);
    config["tenant"]["roles"] = roles;
    let access = config["tenant"]["access"].as_array_mut().unwrap();
    for (email, role) in members {
        access.push(json!({ "provider": "mattrax", "email": email.as_str(), "role": role }));
    }
    server.deploy(tenant, &config).await;
}

#[tokio::test]
async fn enrollment_options_need_a_caller_who_may_enroll_in_the_tenant() {
    let server = TestServer::builder().fake_oidc().build().await;
    let tenant = server.tenant().await;
    let self_enroller = unique_email("self");
    let manager = unique_email("manager");
    let viewer = unique_email("viewer");
    let stranger = unique_email("stranger");
    deploy_members(
        &server,
        &tenant,
        json!({ "shared-manager": ["devices:manage"], "viewer": ["devices:read"] }),
        &[
            (&self_enroller, "self-enrollment"),
            (&manager, "shared-manager"),
            (&viewer, "viewer"),
        ],
    )
    .await;
    let path = format!("/api/v1/tenants/{}/enrollment", tenant.id);

    server
        .get(&path)
        .send()
        .await
        .assert_error(StatusCode::UNAUTHORIZED, "unauthorized");
    for email in [&self_enroller, &manager] {
        let credential = server.session_for(email).await;
        server
            .get_as(&path, &credential)
            .send()
            .await
            .assert_status(StatusCode::OK);
    }
    let credential = server.session_for(&viewer).await;
    server
        .get_as(&path, &credential)
        .send()
        .await
        .assert_error(StatusCode::FORBIDDEN, "insufficient-permission");
    let credential = server.session_for(&stranger).await;
    server
        .get_as(&path, &credential)
        .send()
        .await
        .assert_error(StatusCode::FORBIDDEN, "no-access");
}

#[tokio::test]
async fn enrollment_options_of_an_unknown_tenant_are_not_found() {
    let server = TestServer::builder().fake_oidc().build().await;
    let tenant = server.tenant().await;
    server
        .get_as(
            "/api/v1/tenants/tnt_00000000000000000000000000/enrollment",
            &tenant.token,
        )
        .send()
        .await
        .assert_error(StatusCode::NOT_FOUND, "tenant-not-found");
}
