//! Helpers for the tenant administration API: secrets, files and deployments.
//!
//! Configurations are built as JSON so tests can add secret and file
//! references anywhere the schema allows them:
//!
//! ```ignore
//! let password = server.create_secret_version(&tenant, "wifi-password", "hunter2").await;
//! let mut config = config_json(&tenant);
//! config["tenant"]["domain"] = secret_ref(&password.name, password.version);
//! let deployment = server.deploy(&tenant, &config).await;
//! ```

use mttx_api::DeploymentUploads;
use mttx_domain::{
    Deployment, DeploymentId, FileInfo, SecretName, SecretVersionInfo, Sha256, UploadTarget,
};
use serde_json::{Value, json};

use crate::server::{TestServer, TestTenant};
use crate::util::PUBLIC_URL;
use http::StatusCode;

/// The smallest valid resolved configuration for `tenant` as JSON, whose
/// access grants the owner administrator through `mattrax`.
pub fn config_json(tenant: &TestTenant) -> Value {
    json!({
        "tenant": {
            "id": tenant.id.as_str(),
            "name": "Acme",
            "access": [{ "provider": "mattrax", "email": tenant.owner.as_str(), "role": "administrator" }],
        },
    })
}

/// A resolved secret reference, `{"$secret": name, "version": version}`.
pub fn secret_ref(name: &SecretName, version: u32) -> Value {
    json!({ "$secret": name.as_str(), "version": version })
}

/// A resolved file reference, usable as `tenant.icon`.
pub fn file_ref(file: &FileInfo) -> Value {
    json!({
        "$file": {
            "sha256": file.sha256.as_hex(),
            "size": file.size,
            "name": "icon.png",
        }
    })
}

impl TestServer {
    pub async fn create_secret_version(
        &self,
        tenant: &TestTenant,
        name: &str,
        value: &str,
    ) -> SecretVersionInfo {
        self.post_as(
            format!("/api/v1/tenants/{}/secrets/{name}/versions", tenant.id),
            &tenant.token,
        )
        .json(json!({ "value": value }))
        .send()
        .await
        .assert_status(StatusCode::CREATED)
        .json()
    }

    /// Stages `bytes` as a file of `tenant`. They are uploaded with the first deployment that
    /// references them, so the file is returned now and needs no upload of its own.
    pub fn stage_file(&self, tenant: &TestTenant, bytes: &[u8]) -> FileInfo {
        let file = FileInfo {
            sha256: Sha256::from_bytes(bytes),
            size: bytes.len() as u64,
        };
        self.staged
            .lock()
            .expect("staged files")
            .insert((tenant.id.clone(), file.sha256.clone()), bytes.to_vec());
        file
    }

    /// Creates a draft of `config` and returns its uploads, without uploading any file.
    pub async fn create_draft(&self, tenant: &TestTenant, config: &Value) -> DeploymentUploads {
        self.post_as(
            format!("/api/v1/tenants/{}/deployments", tenant.id),
            &tenant.token,
        )
        .json(json!({ "config": config }))
        .send()
        .await
        .assert_status(StatusCode::CREATED)
        .json()
    }

    /// Uploads each target from the bytes staged for `tenant`, as a client would.
    pub async fn upload_targets(&self, tenant: &TestTenant, uploads: &[UploadTarget]) {
        for target in uploads {
            match target {
                UploadTarget::Single(single) => {
                    let bytes = self.staged_bytes(tenant, &single.sha256);
                    self.put(local_path(&single.url))
                        .body(bytes)
                        .send()
                        .await
                        .assert_status(StatusCode::NO_CONTENT);
                }
                UploadTarget::Multipart(multipart) => {
                    let bytes = self.staged_bytes(tenant, &multipart.sha256);
                    for part in &multipart.parts {
                        let start =
                            usize::try_from(u64::from(part.part_number - 1) * multipart.part_size)
                                .expect("part offset");
                        let end = (start
                            + usize::try_from(multipart.part_size).expect("part size"))
                        .min(bytes.len());
                        self.put(local_path(&part.url))
                            .body(bytes[start..end].to_vec())
                            .send()
                            .await
                            .assert_status(StatusCode::NO_CONTENT);
                    }
                }
            }
        }
    }

    fn staged_bytes(&self, tenant: &TestTenant, sha256: &Sha256) -> Vec<u8> {
        self.staged
            .lock()
            .expect("staged files")
            .get(&(tenant.id.clone(), sha256.clone()))
            .unwrap_or_else(|| panic!("file {sha256} was not staged for this tenant"))
            .clone()
    }

    /// Commits a draft, making it a pending deployment.
    pub async fn commit_deployment(
        &self,
        tenant: &TestTenant,
        deployment: &DeploymentId,
    ) -> Deployment {
        self.post_as(
            format!(
                "/api/v1/tenants/{}/deployments/{deployment}/commit",
                tenant.id
            ),
            &tenant.token,
        )
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json()
    }

    /// Ask for a download URL for `sha256`, which `deployment` must reference, and return its path on this server.
    pub async fn download_url(
        &self,
        tenant: &TestTenant,
        deployment: &DeploymentId,
        sha256: &Sha256,
    ) -> String {
        let response: Value = self
            .post_as(
                format!(
                    "/api/v1/tenants/{}/deployments/{deployment}/downloads",
                    tenant.id
                ),
                &tenant.token,
            )
            .json(json!({ "sha256": [sha256.as_hex()] }))
            .send()
            .await
            .assert_status(StatusCode::OK)
            .json();
        local_path(
            response["downloads"][0]["url"]
                .as_str()
                .expect("download url"),
        )
    }

    /// Create a pending deployment of `config`: the draft, its staged files, and the commit.
    pub async fn create_deployment(&self, tenant: &TestTenant, config: &Value) -> Deployment {
        let uploads = self.create_draft(tenant, config).await;
        self.upload_targets(tenant, &uploads.uploads).await;
        self.commit_deployment(tenant, &uploads.id).await
    }

    /// Approve a deployment, which also makes it active.
    pub async fn approve_deployment(
        &self,
        tenant: &TestTenant,
        deployment: &Deployment,
        force: bool,
    ) -> Deployment {
        self.post_as(
            format!(
                "/api/v1/tenants/{}/deployments/{}/approve",
                tenant.id, deployment.id
            ),
            &tenant.token,
        )
        .json(json!({ "force": force }))
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json()
    }

    /// Create and approve a deployment of `config`, making it active, and wait for the
    /// background work its activation started.
    pub async fn deploy(&self, tenant: &TestTenant, config: &Value) -> Deployment {
        let deployment = self.create_deployment(tenant, config).await;
        let deployment = self.approve_deployment(tenant, &deployment, false).await;
        self.background.finished().await;
        deployment
    }
}

/// Strip the server's public URL so a returned link can be requested in
/// process.
fn local_path(url: &str) -> String {
    url.strip_prefix(PUBLIC_URL)
        .unwrap_or_else(|| panic!("{url} is not on {PUBLIC_URL}"))
        .to_owned()
}
