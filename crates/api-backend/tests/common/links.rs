//! Helpers for the Cloud Services link flow, shared by the services and cloud tests.
#![allow(dead_code, clippy::unwrap_used)]

use mttx_api::StartTenantLinkResponse;
use mttx_testkit::{
    FakeHttp, FakeResponse, StatusCode, TestResponseExt as _, TestServer, TestTenant,
};
use serde_json::json;

/// The `CompleteResponse` Cloud Services returns for a link, approved by `approver`.
pub fn complete_response(link_id: &str, hosted: bool, approver: &str) -> FakeResponse {
    FakeResponse::json(
        StatusCode::OK,
        &json!({
            "link_id": link_id,
            "hosted": hosted,
            "approver": { "email": approver, "user_id": approver },
            "organization_id": "org_1",
        }),
    )
}

/// The `state` query parameter of an approval URL.
pub fn approval_state(approve_url: &str) -> String {
    url::Url::parse(approve_url)
        .unwrap()
        .query_pairs()
        .find(|(name, _)| name == "state")
        .map(|(_, value)| value.into_owned())
        .unwrap()
}

/// Starts a link approval for `tenant`.
pub async fn start_link(
    server: &TestServer,
    tenant: &TestTenant,
    return_to: Option<&str>,
) -> StartTenantLinkResponse {
    server
        .post_as(
            format!("/api/v1/tenants/{}/services/link", tenant.id),
            &tenant.token,
        )
        .json(json!({ "return_to": return_to }))
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json()
}

/// Completes an approval through the browser callback and returns the redirect target.
pub async fn complete_callback(server: &TestServer, state: &str, code: &str) -> String {
    let state: String = url::form_urlencoded::byte_serialize(state.as_bytes()).collect();
    let response = server
        .get(format!("/services/link/callback?code={code}&state={state}"))
        .send()
        .await
        .assert_status(StatusCode::SEE_OTHER);
    response.header("location").unwrap().to_owned()
}

/// A tenant linked through the callback as a self-hosted link.
pub async fn linked_tenant(server: &TestServer, fake: &FakeHttp) -> (TestTenant, String) {
    let tenant = server.tenant().await;
    let started = start_link(server, &tenant, Some(&format!("/t/{}", tenant.id))).await;
    fake.enqueue(complete_response("tl_test", false, tenant.owner.as_str()));
    complete_callback(server, &approval_state(&started.approve_url), "code-1").await;
    (tenant, "tl_test".to_owned())
}
