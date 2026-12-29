//! Cloud Services and the server's connection to it. Checked at every dashboard:
//! it asks a server key about an account only if Cloud Services issued that
//! account an ID token for that key, so a key announcing the world's origin is
//! never asked about accounts that only signed in to the world's server. Checked
//! after every step: a delivered purge leaves its
//! tenant with no live subscription; a hosted tenant never has more active devices
//! than the allowance in force when they were admitted, so it passes its free
//! devices only while an unlimited (subscribed) allowance is valid, and when Cloud
//! Services is unreachable after its allowance expired it is held to its free
//! devices. Checked after healing: a connected server answers every account's
//! access as its active configurations say, and every tenant's allowance is Cloud
//! Services'.

use std::collections::{BTreeMap, BTreeSet};

use mttx_services_sdk::{AccessReply, AccessRequest, CloudRequest, Outcome as CloudOutcome};

use crate::base::config::ServicesMode;
use crate::base::failure::Failure;
use crate::base::people::Actor;
use crate::fakes::cloud::FREE_DEVICES;
use crate::fakes::services::account;
use crate::services::DashboardEntry;
use crate::world::World;

/// A check of the Cloud Services allowance.
pub(crate) struct AllowanceCheck {
    at: i64,
    /// Each live tenant's devices, and whether Cloud Services had answered it as hosted.
    tenants: BTreeMap<String, (u32, bool)>,
}

impl World {
    /// The properties checked after every step.
    pub(crate) async fn check_services(&mut self) -> Result<(), Failure> {
        if self.config().services == ServicesMode::Off {
            return Ok(());
        }
        self.check_allowance().await?;
        self.check_purge_ends_billing()?;
        let connected = self.env.cloud_services().cloud().connected_replicas();
        let replicas: BTreeSet<usize> = (0..self.env.replica_count())
            .filter(|replica| self.env.replica(*replica).state.services_enabled())
            .collect();
        if !replicas.is_empty() && connected.is_superset(&replicas) {
            self.env.cover("services-connected");
        } else if !connected.is_empty() {
            self.env.cover("services-partly-connected");
        }
        Ok(())
    }

    /// The dashboard asks only the key each entry lists, and only a key Cloud Services
    /// issued the account an ID token for: never a key that merely announced the
    /// origin of a server the account signed in to.
    pub(crate) fn check_dashboard_routing(
        &self,
        actor: Actor,
        entries: &[DashboardEntry],
    ) -> Result<(), Failure> {
        let subject = actor.email();
        for entry in entries {
            if let Some(asked) = entry.asked.iter().find(|asked| {
                **asked != entry.key
                    || !self
                        .env
                        .cloud_services()
                        .sso_issued(subject.as_str(), asked)
            }) {
                return Err(Failure::new(
                    "dashboard-routing",
                    format!(
                        "the dashboard asked {asked} about {actor:?} while listing {}, but Cloud Services issued {actor:?} ID tokens only for {:?}",
                        entry.key,
                        self.env.cloud_services().sso_routes(subject.as_str())
                    ),
                ));
            }
        }
        Ok(())
    }

    /// A hosted tenant Cloud Services has answered never gains devices past its free
    /// ones, except while an unlimited allowance Cloud Services answered it is still
    /// valid: an unsubscribed tenant is held to its free devices, a lapsed subscription
    /// stops counting once its period ends, and a server that can't reach Cloud
    /// Services after its allowance expired falls back to the free devices.
    async fn check_allowance(&mut self) -> Result<(), Failure> {
        let Some(key) = self.env.cloud_services().server_key() else {
            return Ok(());
        };
        let fail = |error: String| Failure::new("setup", error);
        let now = self.env.clock().now().unix_timestamp();
        let previous = self.env.take_allowance_checked();
        let mut checked = BTreeMap::new();
        let live: Vec<crate::state::tenant::TenantModel> = self
            .env
            .tenants()
            .filter(|tenant| tenant.live())
            .cloned()
            .collect();
        for model in live {
            let id = model.id.clone();
            let counted = self
                .env
                .depot()
                .tenant_enrolled_device_count(&id)
                .await
                .map_err(|error| fail(error.to_string()))?;
            let cloud = self.env.cloud_services().cloud();
            let tenant = (key.clone(), model.id.to_string());
            let hosted = cloud.hosted(&key);
            let answered = hosted && cloud.answered(&key, &tenant.1);
            let unlimited_until = cloud.unlimited_until(&key, &tenant.1);
            let offline = cloud.connected_replicas().is_empty();
            let subscribed = cloud.subscribed(&key, model.id.as_str());
            drop(cloud);
            checked.insert(model.id.to_string(), (counted, answered));
            if answered && !subscribed && counted >= FREE_DEVICES {
                self.env.cover("free-devices-used");
            }
            let Some((since, before)) = previous
                .as_ref()
                .and_then(|check| Some((check.at, *check.tenants.get(model.id.as_str())?)))
            else {
                continue;
            };
            let (before, was_answered) = before;
            let unlimited = unlimited_until.is_some_and(|until| since < until);
            if hosted && was_answered && counted > before && counted > FREE_DEVICES && !unlimited {
                return Err(Failure::new(
                    if offline {
                        "free-devices-offline"
                    } else {
                        "allowance"
                    },
                    format!(
                        "hosted tenant {} went from {before} to {counted} devices, past its {FREE_DEVICES} free devices, with no unlimited allowance valid at {since} (last valid until {unlimited_until:?})",
                        model.id
                    ),
                ));
            }
        }
        self.env.set_allowance_checked(Some(AllowanceCheck {
            at: now,
            tenants: checked,
        }));
        Ok(())
    }

    /// A purge Cloud Services received cancels its tenant's subscription.
    fn check_purge_ends_billing(&self) -> Result<(), Failure> {
        let cloud = self.env.cloud_services().cloud();
        if let Some((key, tenant)) = cloud.first_live_purge() {
            return Err(Failure::new(
                "purge-ends-billing",
                format!("purged tenant {tenant} on {key} still has a live subscription"),
            ));
        }
        Ok(())
    }

    /// Liveness: once every replica is connected again, the server answers
    /// each account's access as its active configurations give it, and every
    /// tenant's allowance, once reported, is Cloud Services'.
    pub(crate) async fn converged_services(&mut self) -> Result<(), Failure> {
        if self.config().services == ServicesMode::Off {
            return Ok(());
        }
        let fail = |detail: String| Failure::new("services-liveness", detail);
        if self.env.cloud_services().server_key().is_none() {
            return Err(fail(
                "no replica ever authenticated to Cloud Services".to_owned(),
            ));
        }
        let connected = self.env.cloud_services().cloud().connected_replicas();
        for (index, replica) in self.env.replicas().enumerate() {
            if !replica.state.services_enabled() {
                continue;
            }
            if !replica.state.cloud.services.status().connected || !connected.contains(&index) {
                return Err(fail(format!(
                    "replica {index} isn't connected to Cloud Services after healing (Cloud Services sees {connected:?})"
                )));
            }
        }
        let enabled = self
            .env
            .replicas()
            .any(|replica| replica.state.services_enabled());
        for actor in Actor::ALL.into_iter().filter(|_| enabled) {
            let request = CloudRequest::Access(AccessRequest {
                account: account(actor.email().as_str()),
            });
            match self.cloud_request(request).await? {
                Some((_, CloudOutcome::Ok(body))) => {
                    let reply: AccessReply = serde_json::from_value(body.clone())
                        .map_err(|error| fail(format!("access answered {body}: {error}")))?;
                    self.judge_access(actor, &reply.tenants)
                        .map_err(|failure| fail(failure.to_string()))?;
                }
                other => {
                    return Err(fail(format!(
                        "the connected server couldn't answer access for {actor:?}: {other:?}"
                    )));
                }
            }
        }
        self.usage(0)
            .await
            .map_err(|failure| fail(failure.to_string()))?;
        self.env.cover("services-converged");
        Ok(())
    }
}
