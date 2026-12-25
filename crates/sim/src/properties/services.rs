//! Cloud Services and the server's connection to it. Checked after every
//! step: a routing row exists only for a server that forwarded a fresh ID
//! token Cloud issued for that server's origin; a delivered purge leaves its
//! tenant with no live subscription; a hosted tenant past its free devices,
//! without a subscription and blocked by its flags never gains a device; a
//! subscribed tenant Cloud Services has answered since is never blocked. Checked
//! after healing: a connected server answers every account's access as its active
//! configurations say, and every tenant's flags are Cloud Services'.

use std::collections::{BTreeMap, BTreeSet};

use mttx_domain::TenantId;
use mttx_services_sdk::{AccessReply, AccessRequest, CloudRequest, Outcome as CloudOutcome};

use crate::actions::Actor;
use crate::cloud::FREE_DEVICES;
use crate::services::account;
use crate::world::{Failure, ServicesMode, World};

impl World {
    /// The properties checked after every step.
    pub(crate) async fn check_services(&mut self) -> Result<(), Failure> {
        if self.config().services == ServicesMode::Off {
            return Ok(());
        }
        self.check_routing()?;
        self.check_free_devices().await?;
        self.check_purge_ends_billing()?;
        let connected = self.services.fake.cloud().connected_replicas();
        let replicas: BTreeSet<usize> = (0..self.replicas.len())
            .filter(|replica| self.replicas[*replica].state.services_enabled())
            .collect();
        if !replicas.is_empty() && connected.is_superset(&replicas) {
            self.coverage.insert("services-connected");
        } else if !connected.is_empty() {
            self.coverage.insert("services-partly-connected");
        }
        Ok(())
    }

    /// Every routing row was made by a `signed_in` that Cloud Services accepted, and
    /// every accepted one carried a token it issued, fresh, for the origin
    /// its server announced. Nothing else routes an account.
    fn check_routing(&self) -> Result<(), Failure> {
        let cloud = self.services.fake.cloud();
        for sign_in in cloud.sign_ins.iter().filter(|sign_in| sign_in.accepted) {
            if !(sign_in.genuine && sign_in.fresh) {
                return Err(Failure::new(
                    "routing-genuine",
                    format!(
                        "Cloud Services routed {sign_in:?}, which isn't a fresh token it issued for its origin"
                    ),
                ));
            }
        }
        for ((subject, key), origin) in &cloud.routes {
            let forwarded = cloud.sign_ins.iter().any(|sign_in| {
                sign_in.accepted
                    && sign_in.key == *key
                    && sign_in.subject == *subject
                    && sign_in.origin == *origin
            });
            if !forwarded {
                return Err(Failure::new(
                    "routing-genuine",
                    format!(
                        "{subject} is routed to {key} at {origin}, but no accepted sign-in made that row"
                    ),
                ));
            }
        }
        Ok(())
    }

    /// A hosted tenant without a live subscription whose stored flags block it, at or
    /// past its free devices, gains no device until something changes in Cloud Services:
    /// the server refuses with the stored flags and asks Cloud Services before refusing.
    /// A subscribed tenant Cloud Services answered `usage` for since subscribing is
    /// never blocked by its stored flags.
    async fn check_free_devices(&mut self) -> Result<(), Failure> {
        let Some(key) = self.services.server_key() else {
            return Ok(());
        };
        let fail = |error: String| Failure::new("setup", error);
        let mut blocked = BTreeMap::new();
        for model in self.tenants.iter().filter(|tenant| tenant.live()) {
            let id = TenantId::parse(&model.id).map_err(|error| fail(format!("{error:?}")))?;
            let counted = self
                .shared
                .depot
                .tenant_enrolled_device_count(&id)
                .await
                .map_err(|error| fail(error.to_string()))?;
            let stored = mttx_api_backend::services::flags(&self.replicas[0].state, &id)
                .await
                .map_err(fail)?
                .enrollment_blocked;
            let cloud = self.services.fake.cloud();
            let hosted = cloud.hosted(&key);
            let subscribed = cloud.subscribed(&key, &model.id);
            let answered = cloud.answered.contains(&(key.clone(), model.id.clone()));
            drop(cloud);
            if let Some(before) = self.blocked.get(&model.id)
                && counted > *before
                && hosted
                && !subscribed
            {
                return Err(Failure::new(
                    "free-devices",
                    format!(
                        "tenant {} went from {before} to {counted} devices while hosted, past its free devices, unsubscribed and blocked",
                        model.id
                    ),
                ));
            }
            if subscribed && answered && stored {
                return Err(Failure::new(
                    "subscribed-unblocked",
                    format!(
                        "tenant {} is subscribed and Cloud Services answered since, but its flags block it",
                        model.id
                    ),
                ));
            }
            if stored && hosted && !subscribed && counted >= FREE_DEVICES {
                self.coverage.insert("free-devices-used");
                blocked.insert(model.id.clone(), counted);
            }
        }
        self.blocked = blocked;
        Ok(())
    }

    /// A purge Cloud Services received cancels its tenant's subscription.
    fn check_purge_ends_billing(&self) -> Result<(), Failure> {
        let cloud = self.services.fake.cloud();
        if let Some((key, tenant)) = cloud
            .purges
            .iter()
            .find(|(key, tenant)| cloud.subscribed(key, tenant))
        {
            return Err(Failure::new(
                "purge-ends-billing",
                format!("purged tenant {tenant} on {key} still has a live subscription"),
            ));
        }
        Ok(())
    }

    /// Liveness: once every replica is connected again, the server answers
    /// each account's access as its active configurations give it, and every
    /// tenant's flags, once reported, are Cloud Services'.
    pub(crate) async fn converged_services(&mut self) -> Result<(), Failure> {
        if self.config().services == ServicesMode::Off {
            return Ok(());
        }
        let fail = |detail: String| Failure::new("services-liveness", detail);
        if self.services.server_key().is_none() {
            return Err(fail(
                "no replica ever authenticated to Cloud Services".to_owned(),
            ));
        }
        let connected = self.services.fake.cloud().connected_replicas();
        for (index, replica) in self.replicas.iter().enumerate() {
            if !replica.state.services_enabled() {
                continue;
            }
            if !replica.state.services.status().connected || !connected.contains(&index) {
                return Err(fail(format!(
                    "replica {index} isn't connected to Cloud Services after healing (Cloud Services sees {connected:?})"
                )));
            }
        }
        let enabled = self
            .replicas
            .iter()
            .any(|replica| replica.state.services_enabled());
        for actor in Actor::ALL.into_iter().filter(|_| enabled) {
            let request = CloudRequest::Access(AccessRequest {
                account: account(&actor.email()),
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
        self.coverage.insert("services-converged");
        Ok(())
    }
}
