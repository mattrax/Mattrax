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

use mttx_domain::{Deployment, FileInfo, SecretName, SecretVersionInfo, Sha256};
use serde_json::{Value, json};

use crate::server::{PUBLIC_URL, TestServer, TestTenant};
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

    /// Upload `bytes` through the file upload flow and return its metadata.
    pub async fn upload_file(&self, tenant: &TestTenant, bytes: &[u8]) -> FileInfo {
        let file = FileInfo {
            sha256: Sha256::from_bytes(bytes),
            size: bytes.len() as u64,
        };
        let url = self.upload_url(tenant, &file).await.unwrap_or_else(|| {
            panic!("the server already has file {}", file.sha256);
        });
        self.put(url)
            .body(bytes.to_vec())
            .send()
            .await
            .assert_status(StatusCode::NO_CONTENT);
        file
    }

    /// Ask for an upload target for `file` and return its path on this
    /// server, or `None` when the server already has the file.
    pub async fn upload_url(&self, tenant: &TestTenant, file: &FileInfo) -> Option<String> {
        let response: Value = self
            .post_as(
                format!("/api/v1/tenants/{}/files/uploads", tenant.id),
                &tenant.token,
            )
            .json(json!({ "files": [{ "sha256": file.sha256.as_hex(), "size": file.size }] }))
            .send()
            .await
            .assert_status(StatusCode::OK)
            .json();
        let uploads = response["uploads"].as_array().expect("uploads array");
        let upload = uploads.first()?;
        assert_eq!(
            upload["kind"], "single",
            "unexpected upload target: {upload}"
        );
        Some(local_path(upload["url"].as_str().expect("upload url")))
    }

    /// Ask for a download URL for `sha256` and return its path on this server.
    pub async fn download_url(&self, tenant: &TestTenant, sha256: &Sha256) -> String {
        let response: Value = self
            .post_as(
                format!("/api/v1/tenants/{}/files/downloads", tenant.id),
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

    /// Create a pending deployment of `config`.
    pub async fn create_deployment(&self, tenant: &TestTenant, config: &Value) -> Deployment {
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
                tenant.id,
                deployment.version.get()
            ),
            &tenant.token,
        )
        .json(json!({ "force": force }))
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json()
    }

    /// Create and approve a deployment of `config`, making it active.
    pub async fn deploy(&self, tenant: &TestTenant, config: &Value) -> Deployment {
        let deployment = self.create_deployment(tenant, config).await;
        self.approve_deployment(tenant, &deployment, false).await
    }
}

/// Strip the server's public URL so a returned link can be requested in
/// process.
fn local_path(url: &str) -> String {
    url.strip_prefix(PUBLIC_URL)
        .unwrap_or_else(|| panic!("{url} is not on {PUBLIC_URL}"))
        .to_owned()
}
