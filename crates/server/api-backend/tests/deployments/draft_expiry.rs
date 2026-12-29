#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::disallowed_macros,
    reason = "test code reads the wall clock and OS randomness"
)]
#![allow(clippy::unwrap_used)]
//! Expiring drafts frees exactly the objects no other deployment uses, and a committed draft's
//! objects are always there.

use std::sync::Arc;

use mttx_api_backend::deploy::keys::object_key;
use mttx_api_backend::jobs::purge;
use mttx_depot::{DraftExpiry, ObjectKind};
use mttx_domain::{DeploymentId, FileInfo, Sha256, UploadTarget};
use mttx_testkit::{
    StatusCode, TestClock, TestResponse, TestResponseExt as _, TestServer, TestTenant, file_ref,
    minimal_config,
};
use serde_json::{Value, json};

const HOUR: i64 = 60 * 60;

async fn server_with_clock() -> (TestServer, Arc<TestClock>) {
    let clock = TestClock::start();
    let server = TestServer::builder()
        .clock(clock.clone())
        .fake_oidc()
        .build()
        .await;
    (server, clock)
}

/// The owner's minimal configuration, named `name`.
fn named_config(tenant: &TestTenant, name: &str) -> Value {
    let mut config = serde_json::to_value(minimal_config(&tenant.id, &tenant.owner)).unwrap();
    config["tenant"]["name"] = json!(name);
    config
}

/// The owner's minimal configuration, with `tenant.icon` referencing `file`.
fn config_with_file(tenant: &TestTenant, file: &FileInfo) -> Value {
    let mut config = named_config(tenant, "Acme");
    config["tenant"]["icon"] = file_ref(file);
    config
}

/// Whether storage holds the object a deployment depends on, for every object it records.
async fn objects_present(
    server: &TestServer,
    tenant: &TestTenant,
    deployment: &DeploymentId,
) -> bool {
    for (kind, sha256) in server
        .state
        .store
        .depot
        .deployment_objects(
            &mttx_testkit::tenant_grant::<mttx_authz::DeploymentsWrite>(&tenant.id),
            deployment,
        )
        .await
        .unwrap()
    {
        if server
            .state
            .store
            .storage
            .head(&object_key(&tenant.id, kind, &sha256))
            .await
            .unwrap()
            .is_none()
        {
            return false;
        }
    }
    true
}

/// The configuration object a deployment depends on.
async fn config_of(server: &TestServer, tenant: &TestTenant, deployment: &DeploymentId) -> Sha256 {
    server
        .state
        .store
        .depot
        .deployment_objects(
            &mttx_testkit::tenant_grant::<mttx_authz::DeploymentsWrite>(&tenant.id),
            deployment,
        )
        .await
        .unwrap()
        .into_iter()
        .find(|(kind, _)| *kind == ObjectKind::Config)
        .expect("the deployment's configuration")
        .1
}

/// Expires a draft in the depot only, as a pass that dies after the expiry commits: the objects
/// it freed stay in storage and their deletions stay pending.
async fn expire_without_purging(server: &TestServer, tenant: &TestTenant, draft: &DeploymentId) {
    assert!(matches!(
        server
            .state
            .store
            .depot
            .deployment_draft_expire(
                &mttx_testkit::system_grant::<mttx_authz::Sweep>(&tenant.id),
                draft
            )
            .await
            .unwrap(),
        DraftExpiry::Expired(_)
    ));
}

async fn refresh_uploads(
    server: &TestServer,
    tenant: &TestTenant,
    deployment: &DeploymentId,
) -> mttx_api::DeploymentUploads {
    server
        .post_as(
            format!(
                "/api/v1/tenants/{}/deployments/{deployment}/uploads",
                tenant.id
            ),
            &tenant.token,
        )
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json()
}

async fn commit_draft(
    server: &TestServer,
    tenant: &TestTenant,
    deployment: &DeploymentId,
) -> TestResponse {
    server
        .post_as(
            format!(
                "/api/v1/tenants/{}/deployments/{deployment}/commit",
                tenant.id
            ),
            &tenant.token,
        )
        .send()
        .await
}

fn target_sha256(target: &UploadTarget) -> &Sha256 {
    match target {
        UploadTarget::Single(single) => &single.sha256,
        UploadTarget::Multipart(multipart) => &multipart.sha256,
    }
}

#[tokio::test]
async fn expiring_a_draft_frees_only_the_objects_nothing_else_uses() {
    let (server, clock) = server_with_clock().await;
    let tenant = server.tenant().await;
    let shared = server.stage_file(&tenant, b"shared file");
    let committed = server
        .create_deployment(&tenant, &config_with_file(&tenant, &shared))
        .await;
    let url = server
        .download_url(&tenant, &committed.id, &shared.sha256)
        .await;
    let download = server.get(url).send().await.assert_status(StatusCode::OK);
    assert_eq!(download.body.as_ref(), b"shared file");

    let only_a = server.stage_file(&tenant, b"only draft a");
    let draft_a = server
        .create_draft(&tenant, &config_with_file(&tenant, &only_a))
        .await;
    server.upload_targets(&tenant, &draft_a.uploads).await;
    let config_a = config_of(&server, &tenant, &draft_a.id).await;
    let committed_config = config_of(&server, &tenant, &committed.id).await;

    server.advance_clock(&clock, &tenant.token, 2 * HOUR).await;
    let mut config_b = config_with_file(&tenant, &shared);
    config_b["tenant"]["name"] = json!("Draft B");
    let draft_b = server.create_draft(&tenant, &config_b).await;
    assert!(
        draft_b.uploads.is_empty(),
        "draft B's file is already stored"
    );

    server.advance_clock(&clock, &tenant.token, 23 * HOUR).await;
    purge::expire_drafts(
        &server.state,
        &server.authority().background(),
        server.state.now(),
    )
    .await;

    let storage = &server.state.store.storage;
    let gone = |key: String| async move { storage.head(&key).await.unwrap().is_none() };
    assert!(
        gone(object_key(&tenant.id, ObjectKind::Config, &config_a)).await,
        "draft A's configuration is freed"
    );
    assert!(
        gone(object_key(&tenant.id, ObjectKind::File, &only_a.sha256)).await,
        "draft A's file is freed"
    );
    assert!(
        !gone(object_key(&tenant.id, ObjectKind::File, &shared.sha256)).await,
        "the shared file is kept"
    );
    assert!(
        !gone(object_key(
            &tenant.id,
            ObjectKind::Config,
            &committed_config
        ))
        .await,
        "the committed configuration is kept"
    );

    assert!(objects_present(&server, &tenant, &committed.id).await);
    assert!(objects_present(&server, &tenant, &draft_b.id).await);
    assert!(
        server
            .state
            .store
            .depot
            .deployment_draft(
                &mttx_testkit::tenant_grant::<mttx_authz::DeploymentsWrite>(&tenant.id),
                &draft_a.id
            )
            .await
            .unwrap()
            .is_none()
    );

    let shared_bytes = storage
        .get(&object_key(&tenant.id, ObjectKind::File, &shared.sha256))
        .await
        .unwrap();
    assert_eq!(shared_bytes.as_deref(), Some(&b"shared file"[..]));
    server.commit_deployment(&tenant, &draft_b.id).await;
}

#[tokio::test]
async fn a_draft_created_while_its_file_is_being_freed_must_upload_it_again() {
    let (server, clock) = server_with_clock().await;
    let tenant = server.tenant().await;
    let file = server.stage_file(&tenant, b"file x");

    let draft_a = server
        .create_draft(&tenant, &config_with_file(&tenant, &file))
        .await;
    server.upload_targets(&tenant, &draft_a.uploads).await;

    server.advance_clock(&clock, &tenant.token, 25 * HOUR).await;
    expire_without_purging(&server, &tenant, &draft_a.id).await;

    let mut config_b = config_with_file(&tenant, &file);
    config_b["tenant"]["name"] = json!("Draft B");
    let draft_b = server.create_draft(&tenant, &config_b).await;
    assert!(
        draft_b.existing.is_empty(),
        "a file pending deletion is not stored for a new draft"
    );
    assert_eq!(draft_b.uploads.len(), 1);
    assert_eq!(target_sha256(&draft_b.uploads[0]), &file.sha256);

    let rejected = commit_draft(&server, &tenant, &draft_b.id).await;
    let rejected = rejected.assert_error(StatusCode::UNPROCESSABLE_ENTITY, "missing-files");
    assert!(
        rejected
            .json_value()
            .to_string()
            .contains(&file.sha256.to_string()),
        "the rejection names file X"
    );

    purge::expire_drafts(
        &server.state,
        &server.authority().background(),
        server.state.now(),
    )
    .await;
    assert!(
        server
            .state
            .store
            .storage
            .head(&object_key(&tenant.id, ObjectKind::File, &file.sha256))
            .await
            .unwrap()
            .is_none()
    );

    let refreshed = refresh_uploads(&server, &tenant, &draft_b.id).await;
    assert!(refreshed.existing.is_empty());
    assert_eq!(refreshed.uploads.len(), 1);
    assert_eq!(target_sha256(&refreshed.uploads[0]), &file.sha256);
    server.upload_targets(&tenant, &refreshed.uploads).await;

    let committed = server.commit_deployment(&tenant, &draft_b.id).await;
    let url = server
        .download_url(&tenant, &committed.id, &file.sha256)
        .await;
    let download = server.get(url).send().await.assert_status(StatusCode::OK);
    assert_eq!(download.body.as_ref(), b"file x");
}

#[tokio::test]
async fn a_draft_whose_configuration_is_pending_deletion_cannot_be_committed() {
    let (server, clock) = server_with_clock().await;
    let tenant = server.tenant().await;
    let config = named_config(&tenant, "Shared");

    let draft_a = server.create_draft(&tenant, &config).await;
    server.advance_clock(&clock, &tenant.token, 25 * HOUR).await;
    expire_without_purging(&server, &tenant, &draft_a.id).await;

    let draft_b = server.create_draft(&tenant, &config).await;
    commit_draft(&server, &tenant, &draft_b.id)
        .await
        .assert_error(StatusCode::CONFLICT, "draft-incomplete");
}

#[tokio::test]
async fn committing_an_expired_draft_is_not_found() {
    let (server, clock) = server_with_clock().await;
    let tenant = server.tenant().await;
    let draft = server
        .create_draft(&tenant, &named_config(&tenant, "Expired"))
        .await;

    server.advance_clock(&clock, &tenant.token, 25 * HOUR).await;
    purge::expire_drafts(
        &server.state,
        &server.authority().background(),
        server.state.now(),
    )
    .await;

    commit_draft(&server, &tenant, &draft.id)
        .await
        .assert_error(StatusCode::NOT_FOUND, "deployment-not-found");
}

#[tokio::test]
async fn pending_deletions_left_by_a_crashed_pass_are_finished_by_the_next_pass() {
    let (server, clock) = server_with_clock().await;
    let tenant = server.tenant().await;
    let file = server.stage_file(&tenant, b"crash-test file");
    let draft = server
        .create_draft(&tenant, &config_with_file(&tenant, &file))
        .await;
    server.upload_targets(&tenant, &draft.uploads).await;
    let config = config_of(&server, &tenant, &draft.id).await;
    let storage = &server.state.store.storage;
    let pending = || async {
        server
            .state
            .store
            .depot
            .deployment_object_deletions_pending(100)
            .await
            .unwrap()
            .len()
    };

    clock.advance(25 * HOUR);
    // The expiry commits and records what it freed, then the process dies before the purge deletes anything.
    expire_without_purging(&server, &tenant, &draft.id).await;
    assert_eq!(pending().await, 2);
    assert!(
        storage
            .head(&object_key(&tenant.id, ObjectKind::File, &file.sha256))
            .await
            .unwrap()
            .is_some()
    );
    assert!(
        storage
            .head(&object_key(&tenant.id, ObjectKind::Config, &config))
            .await
            .unwrap()
            .is_some()
    );

    // The next pass finishes the deletions and clears their rows.
    purge::expire_drafts(
        &server.state,
        &server.authority().background(),
        server.state.now(),
    )
    .await;
    assert!(
        storage
            .head(&object_key(&tenant.id, ObjectKind::File, &file.sha256))
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        storage
            .head(&object_key(&tenant.id, ObjectKind::Config, &config))
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(pending().await, 0);
}
