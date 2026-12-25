//! Cloud Services and the server's connection to it. Checked after every
//! step: a routing row exists only for a server that forwarded a fresh ID
//! token Cloud issued for that server's origin; a delivered purge leaves its
//! tenant with no live subscription; Cloud Services never sends a self-hosted
//! server a limit and the server never stores one; every stored limit is the
//! one Cloud Services sent with its version. Checked after healing: a
//! connected server answers every account's access as its active
//! configurations say, and its enrollment limits are Cloud Services'.

use std::collections::BTreeSet;

use mttx_services_sdk::{
    AccessReply, AccessRequest, CloudRequest, Limits, Outcome as CloudOutcome,
};

use crate::actions::Actor;
use crate::services::account;
use crate::world::{Failure, ServicesMode, World};

impl World {
    /// The properties checked after every step.
    pub(crate) async fn check_services(&mut self) -> Result<(), Failure> {
        if self.config().services == ServicesMode::Off {
            return Ok(());
        }
        self.check_routing()?;
        self.check_self_hosted_limits().await?;
        self.check_limit_versions().await?;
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

    /// The limits the server stores, if any.
    async fn stored_limits(&self) -> Result<Option<Limits>, Failure> {
        let fail = |error: String| Failure::new("setup", error);
        let stored = self
            .shared
            .depot
            .pki_state_get(mttx_api_backend::services::LIMITS_STATE)
            .await
            .map_err(|error| fail(error.to_string()))?;
        stored
            .map(|record| {
                serde_json::from_str(&record.value).map_err(|error| fail(error.to_string()))
            })
            .transpose()
    }

    /// Cloud Services never sends a self-hosted server a limit, so a server
    /// only stores a limit Cloud Services sent while its key was hosted.
    async fn check_self_hosted_limits(&self) -> Result<(), Failure> {
        let sent: Vec<(String, Limits)> = self
            .services
            .fake
            .cloud()
            .limits_sent
            .iter()
            .filter(|(_, limits, hosted)| !hosted && limits.limit.is_some())
            .map(|(key, limits, _)| (key.clone(), limits.clone()))
            .collect();
        if let Some((key, limits)) = sent.first() {
            return Err(Failure::new(
                "self-hosted-no-limit",
                format!("Cloud Services sent self-hosted server {key} {limits:?}"),
            ));
        }
        if let Some(stored) = self.stored_limits().await?
            && stored.limit.is_some()
        {
            let cloud = self.services.fake.cloud();
            let while_hosted = cloud.limits_sent.iter().any(|(key, limits, hosted)| {
                *hosted && Some(key) == cloud.server_key.as_ref() && *limits == stored
            });
            if !while_hosted {
                return Err(Failure::new(
                    "self-hosted-no-limit",
                    format!(
                        "the server stores {stored:?}, which Cloud Services never sent while its key was hosted"
                    ),
                ));
            }
        }
        Ok(())
    }

    /// The stored limits are the ones Cloud Services sent with their version:
    /// a stale push or `hello` never overwrites newer ones.
    async fn check_limit_versions(&self) -> Result<(), Failure> {
        let Some(stored) = self.stored_limits().await? else {
            return Ok(());
        };
        let cloud = self.services.fake.cloud();
        let Some(key) = cloud.server_key.clone() else {
            return Ok(());
        };
        let sent = cloud.limit_history.get(&(key, stored.version));
        if sent != Some(&stored) {
            return Err(Failure::new(
                "limit-versions",
                format!(
                    "the server stores {stored:?}, but Cloud Services sent {sent:?} with its version"
                ),
            ));
        }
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
    /// tenant's enrollment limit is Cloud Services'.
    pub(crate) async fn converged_services(&mut self) -> Result<(), Failure> {
        if self.config().services == ServicesMode::Off {
            return Ok(());
        }
        let fail = |detail: String| Failure::new("services-liveness", detail);
        let Some(key) = self.services.server_key() else {
            return Err(fail(
                "no replica ever authenticated to Cloud Services".to_owned(),
            ));
        };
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
        let stored = self.stored_limits().await?.unwrap_or_default();
        let expected = self.services.fake.cloud().limits(&key);
        if stored != expected {
            return Err(fail(format!(
                "the server stores limits {stored:?}, Cloud Services' are {expected:?}"
            )));
        }
        if self.services.fake.cloud().rehosted {
            self.coverage.insert("limits-follow-hosted");
        }
        self.coverage.insert("services-converged");
        Ok(())
    }
}
