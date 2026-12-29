//! The audit log (plan 10). Every committed change the model records has exactly one
//! event, with its kind, the identifiers it is about and the actor that made it. No event
//! crosses tenants. Every `auth.access_denied` is a refusal the model knows was real, and every
//! refusal the model expects was recorded. Purge keeps no event past its tenant's retention.
//! A tailing client sees every event committed while it was connected, once.

use mttx_depot::ObjectKind;
use std::collections::BTreeMap;
use std::collections::BTreeSet;

use mttx_config_schema::DEFAULT_AUDIT_RETENTION_DAYS;
use mttx_domain::audit::{AuditData, AuditEvent, AuditFilter, AuditKind, query};
use mttx_domain::{AuditEventId, TenantId, Timestamp};

use crate::audit::{
    Names, OBSERVED, actor_key, denial_route, event_key, key, locked, poll_connections,
};
use crate::base::failure::Failure;
use crate::base::people::{Actor, Role};
use crate::world::World;

/// The most events one read pages through at a time.
const PAGE: u32 = 500;

/// The entries of `left` that `right` doesn't account for, counting each entry as many times as it appears.
fn difference(left: &[String], right: &[String]) -> Vec<String> {
    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    for item in right {
        *counts.entry(item).or_default() += 1;
    }
    let mut extra = Vec::new();
    for item in left {
        match counts.get_mut(item.as_str()) {
            Some(count) if *count > 0 => *count -= 1,
            _ => extra.push(item.clone()),
        }
    }
    extra
}

fn read_failure(error: impl std::fmt::Display) -> Failure {
    Failure::new("audit-read", error.to_string())
}

impl World {
    /// Every event a tenant's log holds, oldest first.
    pub(crate) async fn audit_events(&self, tenant: &TenantId) -> Result<Vec<AuditEvent>, Failure> {
        let mut events = Vec::new();
        let mut cursor = None;
        loop {
            let page = self
                .shared
                .depot
                .audit_list(tenant, &AuditFilter::All, cursor, PAGE)
                .await
                .map_err(read_failure)?;
            events.extend(page.items);
            match page.next {
                Some(next) => cursor = Some(next),
                None => break,
            }
        }
        events.reverse();
        Ok(events)
    }

    /// The audit log's properties, after every step.
    pub(super) async fn check_audit(&mut self) -> Result<(), Failure> {
        self.take_refusals();
        if let Some(purged_at) = self.audit.purged_at.take() {
            self.check_retention(purged_at).await?;
        }
        let mut logs: BTreeMap<TenantId, Vec<AuditEvent>> = BTreeMap::new();
        for index in 0..self.tenants.len() {
            let model = &self.tenants[index];
            let id = model.id.clone();
            if model.purged {
                self.audit.forget(&id);
                continue;
            }
            let events = self.audit_events(&id).await?;
            if let Some(stray) = events.iter().find(|event| event.tenant != id) {
                return Err(Failure::new(
                    "audit-isolation",
                    format!(
                        "tenant {id}'s log holds an event of tenant {}",
                        stray.tenant
                    ),
                ));
            }
            self.check_committed(&id, &events)?;
            self.check_denials(index, &id, &events)?;
            logs.insert(id, events);
        }
        let pairs = isolation_pairs(logs.keys());
        let one: Vec<(TenantId, TenantId)> = if pairs.is_empty() {
            Vec::new()
        } else {
            vec![pairs[self.steps % pairs.len()].clone()]
        };
        self.check_isolation(&logs, &one).await?;
        self.refresh_tails()
    }

    /// Every committed change the model observes has exactly one event in its tenant's log, with
    /// the same kind, names and actor. An event the model didn't expect is as much a failure.
    fn check_committed(&self, id: &TenantId, events: &[AuditEvent]) -> Result<(), Failure> {
        let mut actual: Vec<String> = events
            .iter()
            .filter(|event| OBSERVED.contains(&event.data.kind()))
            .map(event_key)
            .collect();
        let mut expected: Vec<String> = self
            .audit
            .committed
            .iter()
            .filter(|expected| &expected.tenant == id)
            .map(|expected| expected.key.clone())
            .collect();
        actual.sort();
        expected.sort();
        if actual == expected {
            return Ok(());
        }
        Err(Failure::new(
            "audit-committed",
            format!(
                "tenant {id}'s log is missing {:?} and holds unexpected {:?}",
                difference(&expected, &actual),
                difference(&actual, &expected),
            ),
        ))
    }

    /// The actors that administer a tenant in the model's active configuration.
    pub(crate) fn admins_of(&self, index: usize) -> BTreeSet<Actor> {
        Actor::ALL
            .into_iter()
            .filter(|actor| matches!(self.role_of(*actor, index), Some(Role::Administrator)))
            .collect()
    }

    /// Every denial the log holds was a real refusal, and every refusal the server gave a route
    /// the model drove is in the log.
    fn check_denials(
        &mut self,
        index: usize,
        id: &TenantId,
        events: &[AuditEvent],
    ) -> Result<(), Failure> {
        let denials: Vec<&AuditEvent> = events
            .iter()
            .filter(|event| event.data.kind() == AuditKind::AuthAccessDenied)
            .collect();
        if !denials.is_empty() {
            self.coverage.insert("audit-denied");
        }
        let now = self.admins_of(index);
        self.judge_forward(index, id, &denials, &now)?;
        let mut actual: Vec<String> = denials
            .iter()
            .filter_map(|event| denial_route(event))
            .map(|route| key(AuditKind::AuthAccessDenied, &Names::default(), &route))
            .collect();
        let mut expected: Vec<String> = self
            .audit
            .denials
            .iter()
            .filter(|expected| &expected.tenant == id)
            .map(|expected| expected.key.clone())
            .collect();
        actual.sort();
        expected.sort();
        if actual == expected {
            return Ok(());
        }
        Err(Failure::new(
            "audit-denials",
            format!(
                "tenant {id}'s log is missing refusals {:?} and holds unexpected {:?}",
                difference(&expected, &actual),
                difference(&actual, &expected),
            ),
        ))
    }

    /// Judges the denials a step's refused requests produced, against the administrators the step
    /// began with: a request that ran before the step's own changes was refused by the old state.
    pub(crate) async fn judge_step(&mut self) -> Result<(), Failure> {
        let refused = self.take_refusals();
        let before = self.audit.before_step.borrow().clone();
        for id in refused {
            let Some(index) = self.tenants.iter().position(|tenant| tenant.id == id) else {
                continue;
            };
            let events = self.audit_events(&id).await?;
            let admins = before.get(index).cloned().unwrap_or_default();
            let denials: Vec<&AuditEvent> = events
                .iter()
                .filter(|event| event.data.kind() == AuditKind::AuthAccessDenied)
                .collect();
            self.judge_forward(index, &id, &denials, &admins)?;
        }
        Ok(())
    }

    /// Judges each denial not judged yet: a denial of an administrator is a real refusal only when
    /// the actor administered the tenant both before the step and after it.
    fn judge_forward(
        &mut self,
        index: usize,
        id: &TenantId,
        denials: &[&AuditEvent],
        before: &BTreeSet<Actor>,
    ) -> Result<(), Failure> {
        let fresh: Vec<&AuditEvent> = denials
            .iter()
            .copied()
            .filter(|event| !self.audit.judged.contains(&event.id))
            .collect();
        for event in &fresh {
            let Some(actor) = Actor::ALL
                .into_iter()
                .find(|actor| self.person(*actor) == actor_key(&event.actor))
            else {
                continue;
            };
            let permission = match &event.data {
                AuditData::AuthAccessDenied { permission, .. } => permission.as_deref(),
                _ => None,
            };
            let refused = match (self.role_of(actor, index), permission) {
                (Some(Role::Administrator), _) if before.contains(&actor) => {
                    Some("an administrator")
                }
                (Some(Role::SelfEnrollment), Some("devices:self-enroll")) => {
                    Some("a self-enrolling user refused self-enrollment")
                }
                _ => None,
            };
            if let Some(who) = refused {
                return Err(Failure::new(
                    "audit-denials",
                    format!("tenant {id} recorded a denial of {who}: {}", event.summary),
                ));
            }
        }
        self.audit
            .judged
            .extend(fresh.iter().map(|event| event.id.clone()));
        Ok(())
    }

    /// A tenant's events never appear in another tenant's log, by ID, by a filter on one of its
    /// devices, or by a listing.
    async fn check_isolation(
        &self,
        logs: &BTreeMap<TenantId, Vec<AuditEvent>>,
        pairs: &[(TenantId, TenantId)],
    ) -> Result<(), Failure> {
        let now = self.shared.clock.now();
        for (id, other) in pairs {
            let Some(event) = logs.get(other).and_then(|events| events.first()) else {
                continue;
            };
            let found = self
                .shared
                .depot
                .audit_get(id, &event.id)
                .await
                .map_err(read_failure)?;
            if found.is_some() {
                return Err(Failure::new(
                    "audit-isolation",
                    format!("tenant {id} reads event {} of tenant {other}", event.id),
                ));
            }
            let Some(device) = event.data.subjects().device else {
                continue;
            };
            let filter = query::parse(&format!("device:{device}"), now)
                .map_err(|error| Failure::new("audit-isolation", error.to_string()))?;
            let page = self
                .shared
                .depot
                .audit_list(id, &filter, None, PAGE)
                .await
                .map_err(read_failure)?;
            if let Some(leaked) = page.items.first() {
                return Err(Failure::new(
                    "audit-isolation",
                    format!(
                        "tenant {id} lists event {} of tenant {other} for device {device}",
                        leaked.id
                    ),
                ));
            }
        }
        Ok(())
    }

    /// The retention of a tenant's active configuration, which the default when it sets none.
    async fn retention_days(&self, index: usize) -> Result<u32, Failure> {
        let model = &self.tenants[index];
        let Some(id) = model
            .active
            .and_then(|version| model.deployment_id(version))
        else {
            return Ok(DEFAULT_AUDIT_RETENTION_DAYS);
        };
        let fail = |message: String| Failure::new("audit-retention", message);
        let artefacts = self
            .shared
            .depot
            .deployment_artefacts(&model.id, &id)
            .await
            .map_err(read_failure)?
            .ok_or_else(|| fail(format!("deployment {id} of tenant {} is missing", model.id)))?;
        let key = mttx_api_backend::deploy::keys::object_key(
            &model.id,
            ObjectKind::Config,
            &artefacts.config,
        );
        let bytes = self
            .shared
            .storage
            .get(&key)
            .await
            .map_err(|error| fail(error.to_string()))?
            .ok_or_else(|| fail(format!("the configuration of deployment {id} is missing")))?;
        let config: mttx_config_schema::ResolvedConfig =
            serde_json::from_slice(&bytes).map_err(|error| fail(error.to_string()))?;
        Ok(mttx_config_schema::audit_retention_days(&config.tenant))
    }

    /// After a purge at `purged_at`, no event of a tenant is older than its retention, and the
    /// model stops expecting the events the purge removed.
    async fn check_retention(&mut self, purged_at: Timestamp) -> Result<(), Failure> {
        for index in 0..self.tenants.len() {
            let model = &self.tenants[index];
            if model.purged {
                continue;
            }
            let id = model.id.clone();
            let days = self.retention_days(index).await?;
            let cutoff = purged_at.add_days(-i64::from(days));
            let events = self.audit_events(&id).await?;
            if let Some(old) = events.iter().find(|event| event.at < cutoff) {
                return Err(Failure::new(
                    "audit-retention",
                    format!(
                        "tenant {id} keeps {days} days, but after the purge at {purged_at:?} still holds an event from {:?}",
                        old.at
                    ),
                ));
            }
            let before = self.audit.committed.len() + self.audit.denials.len();
            self.audit
                .committed
                .retain(|expected| expected.tenant != id || expected.at >= cutoff);
            self.audit
                .denials
                .retain(|expected| expected.tenant != id || expected.at >= cutoff);
            if self.audit.committed.len() + self.audit.denials.len() < before {
                self.coverage.insert("audit-purged");
            }
        }
        Ok(())
    }

    /// Once the faults stop, every tailing client has delivered exactly the events committed
    /// while it was connected.
    pub(crate) async fn converged_audit(&mut self) -> Result<(), Failure> {
        self.refresh_tails()?;
        self.audit.stop_poller();
        poll_connections(&self.shared.depot, &self.audit.tails)
            .await
            .map_err(|error| Failure::new("audit-read", error))?;
        let tails: BTreeMap<TenantId, _> = locked(&self.audit.tails).clone().into_iter().collect();
        let mut logs: BTreeMap<TenantId, Vec<AuditEvent>> = BTreeMap::new();
        for tenant in self.tenants.iter().filter(|tenant| !tenant.purged) {
            let events = self.audit_events(&tenant.id).await?;
            logs.insert(tenant.id.clone(), events);
        }
        let all = isolation_pairs(logs.keys());
        self.check_isolation(&logs, &all).await?;
        if tails
            .values()
            .any(|connection| !connection.delivered.is_empty())
        {
            self.coverage.insert("audit-tail-delivered");
        }
        for (id, connection) in tails {
            let events = self.audit_events(&id).await?;
            let committed: Vec<AuditEventId> = events
                .iter()
                .filter(|event| event.at >= connection.connected_at)
                .map(|event| event.id.clone())
                .collect();
            let missing: Vec<&AuditEventId> = committed
                .iter()
                .filter(|id| !connection.delivered.contains(*id))
                .collect();
            let unexpected = connection
                .delivered
                .iter()
                .filter(|delivered| !committed.contains(delivered))
                .count();
            if !missing.is_empty() || unexpected > 0 {
                return Err(Failure::new(
                    "audit-tail",
                    format!(
                        "a tail of tenant {id} missed {missing:?} and delivered {unexpected} event(s) the log doesn't hold"
                    ),
                ));
            }
        }
        Ok(())
    }
}

/// Every ordered pair of distinct tenants, the pairs isolation is checked over.
fn isolation_pairs<'a>(ids: impl Iterator<Item = &'a TenantId>) -> Vec<(TenantId, TenantId)> {
    let ids: Vec<&TenantId> = ids.collect();
    ids.iter()
        .flat_map(|id| {
            ids.iter()
                .filter(move |other| *other != id)
                .map(move |other| ((*id).clone(), (*other).clone()))
        })
        .collect()
}
