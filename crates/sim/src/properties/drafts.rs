//! Drafts. A committed deployment never references an object storage lacks, and
//! a draft is never visible through the API.

use http::Method;
use mttx_domain::DeploymentId;
use serde_json::{Value, json};

use crate::base::failure::{Auth, Failure, expect};
use crate::properties::stored::deployment_ids;
use crate::world::World;

impl World {
    /// Every object a committed deployment references is in storage, after every
    /// step. Expiry and purges run between steps, so a purge that frees a file
    /// still in use fails here.
    pub(crate) async fn check_committed_objects(&self) -> Result<(), Failure> {
        let fail = |message: String| Failure::new("committed-objects", message);
        let depot = &self.env.depot();
        for tenant in depot
            .tenant_list(true)
            .await
            .map_err(|error| fail(error.to_string()))?
        {
            for id in deployment_ids(depot, &tenant.id)
                .await
                .map_err(|error| fail(error.to_string()))?
            {
                let objects = depot
                    .deployment_objects(
                        &mttx_testkit::tenant_grant::<mttx_authz::DeploymentsWrite>(&tenant.id),
                        &id,
                    )
                    .await
                    .map_err(|error| fail(error.to_string()))?;
                for (kind, sha256) in objects {
                    let key = mttx_api_backend::deploy::keys::object_key(&tenant.id, kind, &sha256);
                    let stored = self
                        .env
                        .storage()
                        .head(&key)
                        .await
                        .map_err(|error| fail(error.to_string()))?;
                    if stored.is_none() {
                        return Err(fail(format!(
                            "committed deployment {id} of tenant {} references {kind:?} {sha256}, which storage lacks",
                            tenant.id.as_str()
                        )));
                    }
                }
            }
        }
        Ok(())
    }

    /// A draft is never committed, listed, read, configured or approved: each
    /// read or approve of an abandoned draft answers not found, after every step,
    /// whether or not it has expired or been purged.
    pub(crate) async fn check_drafts(&mut self) -> Result<(), Failure> {
        let replica = self.env.steps() % self.env.replica_count();
        for tenant in 0..self.env.tenant_count() {
            let model = self.env.tenant(tenant).clone();
            if !model.live() || model.drafts.is_empty() {
                continue;
            }
            let Some(credential) = self.env.first_credential(model.creator).cloned() else {
                continue;
            };
            let committed = deployment_ids(&self.env.depot(), &model.id)
                .await
                .map_err(|error| Failure::new("draft-hidden", error.to_string()))?;
            let listed = self
                .env
                .call(
                    &self.services.fake,
                    replica,
                    Method::GET,
                    &format!("/api/v1/tenants/{}/deployments", model.id),
                    Auth::Bearer(&credential),
                    None,
                )
                .await?;
            expect(&listed, "draft-hidden", |status| status == 200)?;
            let listed_ids: Vec<&str> = listed
                .body
                .get("items")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|item| item.get("id").and_then(Value::as_str))
                .collect();
            for draft in &model.drafts {
                if listed_ids.contains(&draft.id.as_str()) {
                    return Err(Failure::new(
                        "draft-hidden",
                        format!("the list of tenant {} shows draft {}", model.id, draft.id),
                    ));
                }
                if committed.contains(&draft.id) {
                    return Err(Failure::new(
                        "draft-hidden",
                        format!("draft {} of tenant {} is committed", draft.id, model.id),
                    ));
                }
                self.check_hidden(replica, &model.id, &draft.id, &credential)
                    .await?;
                self.env.cover("draft-hidden");
                if self.check_purged(&model.id, &draft.id).await? {
                    self.env.cover("draft-purged");
                }
            }
        }
        Ok(())
    }

    async fn check_hidden(
        &self,
        replica: usize,
        tenant: &mttx_domain::TenantId,
        id: &DeploymentId,
        credential: &mttx_testkit::Credential,
    ) -> Result<(), Failure> {
        let base = format!("/api/v1/tenants/{tenant}/deployments/{id}");
        for (method, path, body) in [
            (Method::GET, base.clone(), None),
            (Method::GET, format!("{base}/config"), None),
            (
                Method::POST,
                format!("{base}/approve"),
                Some(json!({ "force": false })),
            ),
        ] {
            let reply = self
                .env
                .call(
                    &self.services.fake,
                    replica,
                    method.clone(),
                    &path,
                    Auth::Bearer(credential),
                    body,
                )
                .await?;
            expect(&reply, "draft-hidden", |status| status == 404).map_err(|_| {
                Failure::new(
                    "draft-hidden",
                    format!(
                        "{method} {path} of draft {id} answered {} {}",
                        reply.status, reply.body
                    ),
                )
            })?;
        }
        Ok(())
    }

    /// Whether a purge has deleted the draft's rows.
    async fn check_purged(
        &self,
        tenant: &mttx_domain::TenantId,
        id: &DeploymentId,
    ) -> Result<bool, Failure> {
        let objects = self
            .env
            .depot()
            .deployment_objects(
                &mttx_testkit::tenant_grant::<mttx_authz::DeploymentsWrite>(tenant),
                id,
            )
            .await
            .map_err(|error| Failure::new("draft-hidden", error.to_string()))?;
        Ok(objects.is_empty())
    }
}
