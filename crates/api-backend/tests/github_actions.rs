#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::disallowed_macros,
    reason = "test code reads the wall clock and OS randomness"
)]
//! What GitHub Actions can do with a tenant through OIDC.

#![allow(clippy::unwrap_used)]

use mttx_domain::Deployment;
use mttx_testkit::{
    GithubActions, GithubJob, StatusCode, TestResponse, TestResponseExt as _, TestServer,
    TestTenant, config_json,
};
use serde_json::{Value, json};

const REPOSITORY: &str = "acme/fleet";
const MAIN: &str = "refs/heads/main";

fn config_with_ci(tenant: &TestTenant, rules: Value) -> Value {
    let mut config = config_json(tenant);
    config["tenant"]["ci"] = json!({ "github": rules });
    config
}

struct Ci {
    server: TestServer,
    tenant: TestTenant,
    token: String,
    _github: GithubActions,
}

impl Ci {
    /// A tenant whose active deployment has `rules`, and a token for a job on
    /// `main` of the trusted repository.
    async fn start(rules: Value) -> Self {
        let github = GithubActions::start().await;
        let server = TestServer::builder().github(&github).build().await;
        let tenant = server.tenant().await;
        server
            .deploy(&tenant, &config_with_ci(&tenant, rules))
            .await;
        let token = github.token(&GithubJob::new(REPOSITORY, MAIN));
        Self {
            server,
            tenant,
            token,
            _github: github,
        }
    }

    fn path(&self, path: &str) -> String {
        format!("/api/v1/tenants/{}{path}", self.tenant.id)
    }

    async fn get(&self, path: &str) -> TestResponse {
        self.server
            .get(self.path(path))
            .bearer(&self.token)
            .send()
            .await
    }

    async fn create_deployment(&self, config: &Value) -> TestResponse {
        self.server
            .post(self.path("/deployments"))
            .bearer(&self.token)
            .json(json!({ "config": config }))
            .send()
            .await
    }
}

#[tokio::test]
async fn github_actions_can_create_a_deployment_by_default_and_nothing_else() {
    let rules = json!([{ "repository": REPOSITORY, "ref": MAIN }]);
    let ci = Ci::start(rules.clone()).await;

    ci.get("/secrets").await.assert_status(StatusCode::OK);
    let created: Deployment = ci
        .create_deployment(&config_with_ci(&ci.tenant, rules))
        .await
        .assert_status(StatusCode::CREATED)
        .json();
    assert!(created.warnings.is_empty(), "{:?}", created.warnings);

    for (method, path, body) in [
        ("PUT", "/secrets/api-key", json!({ "value": "stolen" })),
        ("GET", "/devices", Value::Null),
        (
            "DELETE",
            "/devices/dev_01J00000000000000000000000",
            Value::Null,
        ),
        ("GET", "/deployments", Value::Null),
        ("GET", "/apple/apns", Value::Null),
        ("POST", "/deployments/2/approve", json!({ "force": true })),
        ("POST", "/deployments/2/promote", json!({})),
    ] {
        let request = ci
            .server
            .request(method.parse().unwrap(), ci.path(path))
            .bearer(&ci.token);
        let request = if body.is_null() {
            request
        } else {
            request.json(body)
        };
        request
            .send()
            .await
            .assert_error(StatusCode::FORBIDDEN, "insufficient-scope");
    }
}

#[tokio::test]
async fn a_ci_rule_can_grant_more_scopes() {
    let ci = Ci::start(json!([{
        "repository": REPOSITORY,
        "scopes": ["deployments:write", "secrets:read", "devices:read"],
    }]))
    .await;

    ci.get("/devices").await.assert_status(StatusCode::OK);
    ci.get("/deployments")
        .await
        .assert_error(StatusCode::FORBIDDEN, "insufficient-scope");
}

#[tokio::test]
async fn github_actions_cannot_create_a_deployment_that_removes_its_own_access() {
    let rules = json!([{ "repository": REPOSITORY, "ref": MAIN }]);
    let ci = Ci::start(rules).await;

    for rules in [
        json!([]),
        json!([{ "repository": REPOSITORY, "ref": "refs/heads/release" }]),
        json!([{ "repository": REPOSITORY, "environment": "production" }]),
        json!([{ "repository": REPOSITORY, "scopes": ["secrets:read"] }]),
    ] {
        ci.create_deployment(&config_with_ci(&ci.tenant, rules.clone()))
            .await
            .assert_error(StatusCode::CONFLICT, "github-access-removed");
    }

    let widened = json!([{ "repository": REPOSITORY }]);
    let created: Deployment = ci
        .create_deployment(&config_with_ci(&ci.tenant, widened))
        .await
        .assert_status(StatusCode::CREATED)
        .json();
    assert_eq!(created.warnings.len(), 1, "{:?}", created.warnings);
    assert_eq!(created.warnings[0].code, "ci-changed");
}

#[tokio::test]
async fn approve_promote_and_tenant_writes_cannot_be_granted_to_ci() {
    let server = TestServer::new().await;
    let tenant = server.tenant().await;
    let config = config_with_ci(
        &tenant,
        json!([{
            "repository": REPOSITORY,
            "scopes": ["deployments:write", "deployments:approve", "deployments:promote", "tenants:write"],
        }]),
    );
    let body = server
        .post(format!("/api/v1/tenants/{}/deployments", tenant.id))
        .bearer(&tenant.token)
        .json(json!({ "config": config }))
        .send()
        .await
        .assert_error(StatusCode::UNPROCESSABLE_ENTITY, "invalid-config")
        .json_value();
    let pointers: Vec<(&str, &str)> = body["issues"]
        .as_array()
        .unwrap()
        .iter()
        .map(|issue| {
            (
                issue["code"].as_str().unwrap(),
                issue["pointer"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        pointers,
        [
            ("ci-forbidden-scope", "/tenant/ci/github/0/scopes/1"),
            ("ci-forbidden-scope", "/tenant/ci/github/0/scopes/2"),
            ("ci-forbidden-scope", "/tenant/ci/github/0/scopes/3"),
        ]
    );
}
