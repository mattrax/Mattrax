//! Builds the request an action sends and sends it, for the judges that read the reply.

use http::Method;
use mttx_domain::{DeploymentId, DeviceActionKind, DevicePlatform};
use serde_json::json;

use crate::access::deploy_access;
use crate::domains::saml::SamlWorld;
use crate::domains::services::ServicesWorld;
use crate::reply::{Failure, Reply};
use crate::run::trace::{Action, Intent, Prepared};
use crate::state::Env;
use crate::tenant::model::DeploymentModel;
use crate::tenant::model::TenantModel;

/// Builds the request an action sends, from the model as it stands: the
/// replica, the credential, and what the model should record if the server
/// applies it. `None` when there is nothing to send.
pub(crate) fn request_for(
    env: &mut Env,
    saml: &SamlWorld,
    services: &mut ServicesWorld,
    action: &Action,
) -> Result<Option<Prepared>, Failure> {
    let (actor, replica, tenant) = match action {
        Action::CreateTenant {
            actor,
            replica,
            tenant,
            ..
        }
        | Action::Deploy {
            actor,
            replica,
            tenant,
            ..
        }
        | Action::Approve {
            actor,
            replica,
            tenant,
            ..
        }
        | Action::DeleteTenant {
            actor,
            replica,
            tenant,
        }
        | Action::RestoreTenant {
            actor,
            replica,
            tenant,
        }
        | Action::QueueDeviceAction {
            actor,
            replica,
            tenant,
            ..
        }
        | Action::CancelDeviceAction {
            actor,
            replica,
            tenant,
            ..
        } => (*actor, *replica, *tenant),
        _ => return Ok(None),
    };
    let Some(credential) = env.credentials(actor).into_iter().next().cloned() else {
        return Ok(None);
    };
    let replica = env.replicas.slot(replica);
    let mut prepared = Prepared {
        action: action.clone(),
        replica,
        method: Method::POST,
        path: String::new(),
        credential,
        body: None,
        actor,
        tenant: ((tenant) < env.tenants.count()).then_some(tenant),
        intent: None,
    };
    if let Action::CreateTenant { creator, .. } = action {
        let id = env.replicas.creation_id(&env.tenants, tenant);
        let Some((body, created_by)) =
            services.creation(env, saml, actor, replica, *creator, &id)?
        else {
            return Ok(None);
        };
        prepared.path = "/api/v1/tenants".to_owned();
        prepared.body = Some(body);
        prepared.intent = Some(Intent::Creation {
            id,
            actor,
            created_by,
        });
        return Ok(Some(prepared));
    }
    let Some(tenant) = ((tenant) < env.tenants.count()).then_some(tenant) else {
        return Ok(None);
    };
    let id = env.tenants.at(tenant).id.clone();
    let base = format!("/api/v1/tenants/{id}");
    match action {
        Action::Deploy {
            grants,
            max_devices,
            extras,
            ..
        } => {
            let access = deploy_access(env.tenants.at(tenant).creator, grants);
            if extras.domain {
                env.shared.dns.publish(id.as_str());
            }
            prepared.path = format!("{base}/deployments");
            prepared.body = Some(json!({
                "config": saml.config_with(env, &id, &access, *max_devices, true, extras),
                "message": "simulation",
            }));
            prepared.intent = Some(Intent::Deployment {
                tenant,
                deployment: DeploymentModel {
                    version: 0,
                    id: None,
                    access,
                    android: true,
                    max_devices: *max_devices,
                    extras: extras.clone(),
                },
            });
        }
        Action::Approve { version, force, .. } => {
            let id = approval_target(env.tenants.at(tenant), *version);
            prepared.path = format!("{base}/deployments/{id}/approve");
            prepared.body = Some(json!({ "force": force }));
        }
        Action::DeleteTenant { .. } => {
            prepared.method = Method::DELETE;
            prepared.path = base;
        }
        Action::RestoreTenant { .. } => prepared.path = format!("{base}/restore"),
        Action::QueueDeviceAction { device, kind, .. } => {
            let Some(index) = env
                .tenants
                .at(tenant)
                .device_index(DevicePlatform::Android, *device)
            else {
                return Ok(None);
            };
            if !env.tenants.at(tenant).live() {
                return Ok(None);
            }
            let model = &env.tenants.at(tenant).devices[index];
            let server = model
                .server
                .as_ref()
                .expect("an enrolled device has a server row");
            let device_path = format!("{base}/devices/{}", server.id);
            if *kind == DeviceActionKind::Unenroll && model.unenrolled() {
                prepared.method = Method::DELETE;
                prepared.path = device_path;
            } else {
                prepared.path = format!("{device_path}/actions");
                prepared.body = Some(json!({ "type": kind.as_str() }));
            }
        }
        Action::CancelDeviceAction { device, .. } => {
            let Some(index) = env
                .tenants
                .at(tenant)
                .device_index(DevicePlatform::Android, *device)
            else {
                return Ok(None);
            };
            if !env.tenants.at(tenant).live() {
                return Ok(None);
            }
            let model = &env.tenants.at(tenant).devices[index];
            let Some(pending) = model.actions.iter().find(|action| action.pending()) else {
                return Ok(None);
            };
            let server = model
                .server
                .as_ref()
                .expect("an enrolled device has a server row");
            prepared.method = Method::DELETE;
            prepared.path = format!("{base}/devices/{}/actions/{}", server.id, pending.id);
        }
        _ => return Ok(None),
    }
    Ok(Some(prepared))
}

/// Builds and sends the request for an action whose reply the caller
/// judges itself.
pub(crate) async fn send_once(
    env: &mut Env,
    saml: &SamlWorld,
    services: &mut ServicesWorld,
    action: &Action,
) -> Result<Reply, Failure> {
    let Some(request) = request_for(env, saml, services, action)? else {
        return Err(Failure::new("setup", "the action has no request to send"));
    };
    services.send(env, &request).await
}

/// The deployment an approval targets: the version's ID, or a placeholder when
/// the version was never recorded.
pub(crate) fn approval_target(model: &TenantModel, version: u32) -> DeploymentId {
    model
        .deployment(version)
        .and_then(|deployment| deployment.id.clone())
        .unwrap_or_else(|| DeploymentId::from_label(&format!("dpl_unknown{version}")))
}
