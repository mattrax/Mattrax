//! Links agree, only the requester's organisation, and billing (06, 07).

use crate::services::{Link, ServicesFake};
use crate::world::{Failure, ServerProvider, ServicesMode, World};
use mttx_depot::TenantServiceLinkStatus;

impl World {
    /// The properties that hold after every step: the server's links agree
    /// with Cloud Services', links belong to the organisation their requester
    /// approved, and each organisation's self-hosted quantity matches.
    pub(crate) async fn check_services(&mut self) -> Result<(), Failure> {
        if self.config().services == ServicesMode::Off {
            return Ok(());
        }
        let rows = self.server_links().await?;
        let links: Vec<Link> = self.services.fake.state().links.clone();
        let sso = self.config().provider == ServerProvider::MattraxSso;
        for row in &rows {
            let Some(link) = links.iter().find(|link| link.id == row.link_id) else {
                return Err(Failure::new(
                    "links-agree",
                    format!(
                        "the server holds {}, which Cloud Services never created",
                        row.link_id
                    ),
                ));
            };
            if row.tenant_id.as_str() != link.tenant_id {
                return Err(Failure::new(
                    "links-agree",
                    format!(
                        "the server holds {} for {}, Cloud Services for {}",
                        link.id, row.tenant_id, link.tenant_id
                    ),
                ));
            }
            if !self.services.keys_checked.contains(&link.id) {
                if self.server_public_key(row)? != link.public_key {
                    return Err(Failure::new(
                        "links-agree",
                        format!(
                            "the server's key for {} isn't the one Cloud Services holds",
                            link.id
                        ),
                    ));
                }
                self.services.keys_checked.insert(link.id.clone());
            }
            if row.status == TenantServiceLinkStatus::Revoked && link.active {
                return Err(Failure::new(
                    "links-agree",
                    format!(
                        "Cloud Services holds {} as active, the server as revoked",
                        link.id
                    ),
                ));
            }
            if sso && link.approved_by != link.requested_by {
                return Err(Failure::new(
                    "only-requester-org",
                    format!(
                        "the server holds {}, which {} approved for {} on a Mattrax SSO server",
                        link.id, link.approved_by, link.requested_by
                    ),
                ));
            }
            self.services.held.insert(link.id.clone());
        }
        for link in &links {
            let held_now = rows.iter().any(|row| row.link_id == link.id);
            if link.active && !held_now && self.services.held.contains(&link.id) {
                return Err(Failure::new(
                    "links-agree",
                    format!(
                        "the server let {} go but Cloud Services still holds it as active",
                        link.id
                    ),
                ));
            }
        }
        if self.config().services == ServicesMode::Cloud {
            for tenant in self.tenants.iter().filter(|tenant| !tenant.purged) {
                if self.tenant_exists(&tenant.id).await?
                    && !rows.iter().any(|row| row.tenant_id.as_str() == tenant.id)
                {
                    return Err(Failure::new(
                        "links-agree",
                        format!("Cloud tenant {} has no link and wasn't purged", tenant.id),
                    ));
                }
            }
        }
        let state = self.services.fake.state();
        for (org, organisation) in &state.orgs {
            let live = organisation
                .subscription
                .as_ref()
                .is_some_and(|subscription| subscription.row.live());
            let active = ServicesFake::active_self_hosted(&state, *org);
            if live && organisation.quantity != active {
                return Err(Failure::new(
                    "billing",
                    format!(
                        "{} pays for {} self-hosted links and has {active} active",
                        org.id(),
                        organisation.quantity
                    ),
                ));
            }
        }
        Ok(())
    }

    /// Liveness after healing: links agree between the server and Cloud
    /// Services, and no self-hosted link Cloud Services holds as active lacks a
    /// server row. A revoke reaches the server only through a signed call, so
    /// the statuses must agree only while some replica has Cloud Services on.
    pub(crate) async fn converged_services(&mut self) -> Result<(), Failure> {
        if self.config().services == ServicesMode::Off {
            return Ok(());
        }
        let rows = self.server_links().await?;
        let links: Vec<Link> = self.services.fake.state().links.clone();
        let reachable = (0..self.replicas.len()).any(|replica| self.services_on(replica));
        for row in rows.iter().filter(|_| reachable) {
            let services_active = links
                .iter()
                .any(|link| link.id == row.link_id && link.active);
            let server_active = row.status == TenantServiceLinkStatus::Active;
            if services_active != server_active {
                return Err(Failure::new(
                    "links-converge",
                    format!(
                        "after healing the server holds {} as {:?}, Cloud Services as {}",
                        row.link_id,
                        row.status,
                        if services_active { "active" } else { "revoked" }
                    ),
                ));
            }
        }
        for link in links.iter().filter(|link| link.active && !link.hosted) {
            if !rows.iter().any(|row| row.link_id == link.id) {
                return Err(Failure::new(
                    "links-converge",
                    format!(
                        "after healing Cloud Services holds self-hosted {} as active with no server row",
                        link.id
                    ),
                ));
            }
        }
        let state = self.services.fake.state();
        for (org, organisation) in &state.orgs {
            if let Some(subscription) = &organisation.subscription
                && subscription.row != subscription.truth
            {
                return Err(Failure::new(
                    "billing",
                    format!(
                        "after healing {}'s subscription row is {:?}, Stripe says {:?}",
                        org.id(),
                        subscription.row,
                        subscription.truth
                    ),
                ));
            }
        }
        Ok(())
    }
}
