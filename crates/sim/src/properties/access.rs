//! Effective access (02, 03), tenant list soundness (03), activation is atomic
//! (04) and always administrable (03, 04), probed through the API.

use crate::base::failure::{Auth, Failure, expect, expect_denied};
use crate::base::people::{Actor, Role};
use crate::world::World;
use http::Method;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

impl World {
    /// Every actor's view through the API matches the model on every
    /// replica: the tenants listed, access to each tenant, its active
    /// version, its deployments and its stored configuration.
    pub(super) async fn check_access(&mut self) -> Result<(), Failure> {
        for replica in 0..self.env.replica_count() {
            for actor in Actor::ALL {
                let Some(credential) = self.env.first_credential(actor) else {
                    continue;
                };
                let reply = self
                    .env
                    .call(
                        &self.services.fake,
                        replica,
                        Method::GET,
                        "/api/v1/tenants",
                        Auth::Bearer(credential),
                        None,
                    )
                    .await?;
                expect(&reply, "tenant-list", |status| status == 200)?;
                let listed: BTreeSet<String> = reply
                    .body
                    .get("items")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter_map(|item| item.pointer("/id").and_then(Value::as_str))
                    .map(str::to_owned)
                    .collect();
                let expected: BTreeSet<String> = self
                    .env
                    .visible(actor)
                    .iter()
                    .map(ToString::to_string)
                    .collect();
                if listed != expected {
                    return Err(Failure::new(
                        "tenant-list",
                        format!(
                            "replica {replica} lists {listed:?} to {actor:?}, the active configurations grant {expected:?}"
                        ),
                    ));
                }
            }
        }
        let denied_replica = self.env.steps() % self.env.replica_count();
        for tenant in 0..self.env.tenant_count() {
            let model = &self.env.tenant(tenant);
            if !model.live() {
                self.check_gone(denied_replica, tenant).await?;
                continue;
            }
            for replica in 0..self.env.replica_count() {
                for actor in Actor::ALL {
                    let is_admin = self.env.role_of(actor, tenant) == Some(Role::Administrator);
                    if !is_admin && replica != denied_replica {
                        continue;
                    }
                    let Some(credential) = self.env.first_credential(actor) else {
                        continue;
                    };
                    let reply = self
                        .env
                        .call(
                            &self.services.fake,
                            replica,
                            Method::GET,
                            &format!("/api/v1/tenants/{}", model.id),
                            Auth::Bearer(credential),
                            None,
                        )
                        .await?;
                    if is_admin {
                        expect(&reply, "activation-atomic", |status| status == 200)?;
                        let observed = reply
                            .body
                            .pointer("/active_deployment")
                            .and_then(Value::as_str)
                            .and_then(|id| model.version_of(id));
                        if observed != model.active {
                            return Err(Failure::new(
                                "activation-atomic",
                                format!(
                                    "replica {replica} reports tenant {} on {observed:?}, the model expects {:?}",
                                    model.id, model.active
                                ),
                            ));
                        }
                    } else {
                        expect_denied(&reply, "effective-access")?;
                    }
                }
                let creator = model.creator;
                if let Some(credential) = self.env.first_credential(creator) {
                    let reply = self
                        .env
                        .call(
                            &self.services.fake,
                            replica,
                            Method::GET,
                            &format!("/api/v1/tenants/{}/deployments", model.id),
                            Auth::Bearer(credential),
                            None,
                        )
                        .await?;
                    expect(&reply, "deployments-agree", |status| status == 200)?;
                    let listed = reply
                        .body
                        .get("items")
                        .and_then(Value::as_array)
                        .map(Vec::len);
                    if listed != Some(model.deployments.len()) {
                        return Err(Failure::new(
                            "deployments-agree",
                            format!(
                                "replica {replica} lists {listed:?} deployments of tenant {}, the model has {}",
                                model.id,
                                model.deployments.len()
                            ),
                        ));
                    }
                }
            }
        }
        for tenant in self.env.tenants().filter(|tenant| tenant.live()) {
            let (Some(id), Some(credential), Some(access)) = (
                tenant
                    .active
                    .and_then(|version| tenant.deployment_id(version)),
                self.env.first_credential(tenant.creator),
                tenant.active_access(),
            ) else {
                continue;
            };
            let reply = self
                .env
                .call(
                    &self.services.fake,
                    denied_replica,
                    Method::GET,
                    &format!("/api/v1/tenants/{}/deployments/{id}/config", tenant.id),
                    Auth::Bearer(credential),
                    None,
                )
                .await?;
            expect(&reply, "config-agrees", |status| status == 200)?;
            let stored: BTreeMap<String, String> = reply
                .body
                .pointer("/tenant/access")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter(|entry| {
                    entry.get("provider").and_then(Value::as_str) == Some(self.people_provider())
                })
                .filter_map(|entry| {
                    let email = ["email", "subject"]
                        .iter()
                        .find_map(|field| entry.get(*field).and_then(Value::as_str))?
                        .to_owned();
                    let role = entry.get("role")?.as_str()?.to_owned();
                    Some((email, role))
                })
                .collect();
            let expected: BTreeMap<String, String> = access
                .iter()
                .map(|(actor, role)| (actor.email().to_string(), role.name().to_owned()))
                .collect();
            if stored != expected {
                return Err(Failure::new(
                    "config-agrees",
                    format!(
                        "the stored configuration of {} {id} grants {stored:?}, the model expects {expected:?}; the server said {}",
                        tenant.id, reply.body
                    ),
                ));
            }
            if !stored
                .values()
                .any(|role| role == Role::Administrator.name())
            {
                return Err(Failure::new(
                    "always-administrable",
                    format!(
                        "the active configuration of {} has no administrator",
                        tenant.id
                    ),
                ));
            }
        }
        Ok(())
    }
}
