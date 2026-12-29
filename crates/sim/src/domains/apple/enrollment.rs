use crate::run::trace::{Answer, ScepTwist, Stage};
use crate::tenant::model::AppleDevice;
use std::collections::BTreeMap;

use apple_certs::{Certificate, PrivateKey};
use http::Method;
use mttx_depot::{DeviceListFilter, DevicePlatform};
use mttx_domain::{ApnsId, DeviceState};
use serde_json::json;

use super::*;
use super::{device::*, profiles::*};
use crate::access::{Actor, Role};
use crate::domains::saml::SamlWorld;
use crate::domains::services::ServicesWorld;
use crate::reply::{Auth, Failure, expect, expect_code};
use crate::run::trace::Action;
use crate::state::Env;
use crate::tenant::judge::id_of;
use crate::tenant::model::{DeploymentModel, DeviceModel, Platform, ServerDevice};

impl AppleWorld {
    /// The tenant at `index`, if it exists and is live.
    pub(super) fn apple_tenant(&self, env: &Env, index: usize) -> Option<usize> {
        ((index) < env.tenants.count())
            .then_some(index)
            .filter(|&tenant| env.tenants.at(tenant).live())
    }

    /// The tenant's active deployment, if it has one.
    pub(super) fn apple_active(&self, env: &Env, tenant: usize) -> Option<DeploymentModel> {
        let model = &env.tenants.at(tenant);
        model
            .active
            .and_then(|version| model.deployment(version))
            .cloned()
    }

    /// The Apple device at `device` modulo the tenant's count, if it has any.
    pub(super) fn apple_device(&self, env: &Env, tenant: usize, device: usize) -> Option<usize> {
        env.tenants
            .at(tenant)
            .device_index(DevicePlatform::Apple, device)
    }

    /// The creator redeploys the active configuration with Apple enrollment on,
    /// and approves it. Validation refuses it until the tenant has an APNs
    /// certificate.
    pub(super) async fn apple_enable(
        &mut self,
        env: &mut Env,
        services: &mut ServicesWorld,
        saml: &SamlWorld,
        replica: usize,
        tenant: usize,
    ) -> Result<(), Failure> {
        let Some(tenant) = self.apple_tenant(env, tenant) else {
            return Ok(());
        };
        let creator = env.tenants.at(tenant).creator;
        let Some(active) = self.apple_active(env, tenant) else {
            return Ok(());
        };
        if active.extras.apple || active.access.get(&creator) != Some(&Role::Administrator) {
            return Ok(());
        }
        let Some(credential) = env.credentials(creator).into_iter().next().cloned() else {
            return Ok(());
        };
        let id = env.tenants.at(tenant).id.clone();
        let mut extras = active.extras.clone();
        extras.apple = true;
        let config = saml.config_with(
            env,
            &id,
            &active.access,
            active.max_devices,
            active.android,
            &extras,
        );
        let reply = env
            .requests()
            .call(
                &services.fake_handle(),
                replica,
                Method::POST,
                &format!("/api/v1/tenants/{id}/deployments"),
                Auth::Bearer(&credential),
                Some(json!({ "config": config, "message": "turn on Apple enrollment" })),
            )
            .await?;
        let reply = env
            .requests()
            .commit_created(
                &services.fake_handle(),
                replica,
                &format!("/api/v1/tenants/{id}/deployments"),
                Auth::Bearer(&credential),
                reply,
            )
            .await?;
        if !self.certified.contains(&tenant) {
            expect_code(&reply, 422, "missing-apns", "apple-enrollment")?;
            env.observe.cover("apple-missing-apns");
            return Ok(());
        }
        expect(&reply, "deploy", |status| (200..300).contains(&status))?;
        let id = id_of(&reply)?;
        env.tenants.at_mut(tenant).record_deployment(
            id.clone(),
            &DeploymentModel {
                version: 0,
                id: None,
                access: active.access.clone(),
                android: active.android,
                max_devices: active.max_devices,
                extras,
            },
        );
        let version = env
            .tenants
            .at(tenant)
            .deployment_by_id(id.as_str())
            .map(|deployment| deployment.version)
            .ok_or_else(|| Failure::new("deploy", "the created deployment isn't recorded"))?;
        let approved = crate::domains::dispatch::send_once(
            env,
            saml,
            services,
            &Action::Approve {
                actor: creator,
                replica,
                tenant,
                version,
                force: true,
            },
        )
        .await?;
        expect(&approved, "approve", |status| (200..300).contains(&status))?;
        env.tenants.at_mut(tenant).active = Some(version);
        env.observe.cover("apple-turned-on");
        Ok(())
    }

    /// Installs an APNs certificate for the tenant straight into the depot, as
    /// the testkit does: the import API checks the certificate against Apple's
    /// real roots, which a simulated certificate can't satisfy.
    pub(super) async fn apple_install_apns(
        &mut self,
        env: &mut Env,
        tenant: usize,
    ) -> Result<(), Failure> {
        let Some(tenant) = self.apple_tenant(env, tenant) else {
            return Ok(());
        };
        if self.certified.contains(&tenant) {
            return Ok(());
        }
        let model = &env.tenants.at(tenant);
        let tenant_id = model.id.clone();
        let now = env.shared.clock.now();
        let certificate = Certificate::self_signed_with_uid(
            &mut self.apple_rng(env),
            &maker().apns_key,
            "Simulated APNs",
            APPLE_TOPIC,
            unix(now) - 60,
            unix(now) + LONG_LIFETIME,
        )
        .map_err(|error| Failure::new("setup", format!("APNs certificate: {error}")))?;
        let key_pem = maker()
            .apns_key
            .to_pkcs8_pem()
            .map_err(|error| Failure::new("setup", format!("APNs key: {error}")))?;
        let id = ApnsId::from_label(&format!("aar_{}", env.shared.jti()));
        let grant = mttx_testkit::tenant_grant::<mttx_authz::ApnsWrite>(&tenant_id);
        let actor = grant.principal().actor.clone();
        let encrypted_key = env
            .replicas
            .at(0)
            .state
            .secrets
            .crypto
            .encrypt_bytes(
                &mttx_api_backend::jobs::apple_push::key_purpose(&tenant_id, id.as_str()),
                key_pem.as_bytes(),
            )
            .map_err(|error| Failure::new("setup", format!("APNs key: {error}")))?;
        env.shared
            .depot
            .apple_apns_import(
                &grant,
                mttx_depot::ApnsImportSource::OwnKey {
                    id: id.clone(),
                    apple_id: "it@example.test".to_owned(),
                    encrypted_key,
                    created_at: now,
                },
                mttx_depot::ApnsCertificate {
                    certificate_pem: certificate.to_pem(),
                    topic: APPLE_TOPIC.to_owned(),
                    fingerprint: certificate.fingerprint_sha256(),
                    not_before: now.add_seconds(-60),
                    not_after: now.add_seconds(LONG_LIFETIME),
                    imported_by: actor,
                    imported_at: now,
                },
            )
            .await
            .map_err(|error| Failure::new("setup", error.to_string()))?;
        self.certified.insert(tenant);
        Ok(())
    }

    /// A new simulated device: its UDID, push token and built-in identity.
    pub(super) fn apple_new_device(&self, env: &Env) -> Result<DeviceModel, Failure> {
        let udid = format!("UDID-{:016X}", self.apple_random(env));
        let maker = maker();
        let csr = apple_certs::generate_csr(&maker.identity_key, Some(&udid), Some("iPhone"))
            .map_err(|error| Failure::new("setup", format!("identity CSR: {error}")))?;
        let identity = Certificate::sign_csr(
            &mut self.apple_rng(env),
            &csr,
            &maker.ca,
            &maker.ca_key,
            None,
            None,
            MAKER_VALID_FROM,
            MAKER_VALID_FROM + LONG_LIFETIME,
        )
        .map_err(|error| Failure::new("setup", format!("identity certificate: {error}")))?;
        let scep_key = PrivateKey::generate_rsa_2048(&mut self.apple_rng(env))
            .map_err(|error| Failure::new("setup", format!("SCEP key: {error}")))?;
        let token = self.apple_random(env).to_be_bytes().to_vec();
        Ok(DeviceModel {
            server: None,
            platform: Platform::Apple(AppleDevice {
                serial: format!("SER-{udid}"),
                udid,
                push_token: token,
                hardware_supervised: self.apple_random(env).is_multiple_of(2),
                identity,
                certificate: maker.ca.clone(),
                scep_key,
                registered_push: false,
                supervised: None,
                executions: BTreeMap::new(),
                checked_out: false,
            }),
            actions: Vec::new(),
        })
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "mirrors the fields of the action"
    )]
    pub(super) async fn apple_enroll(
        &mut self,
        env: &mut Env,
        services: &mut ServicesWorld,
        actor: Actor,
        replica: usize,
        tenant: usize,
        shared: bool,
        device: Option<usize>,
        twist: ScepTwist,
        stage: Stage,
    ) -> Result<(), Failure> {
        let Some(tenant) = self.apple_tenant(env, tenant) else {
            return Ok(());
        };
        let existing = match device {
            Some(device) => match self.apple_device(env, tenant, device) {
                Some(index) => Some(index),
                None => return Ok(()),
            },
            None => None,
        };
        let Some(credential) = env.credentials(actor).into_iter().next().cloned() else {
            return Ok(());
        };
        let tenant_id = env.tenants.at(tenant).id.clone();
        if env
            .shared
            .depot
            .tenant_record(&tenant_id)
            .await
            .map_err(|error| Failure::new("setup", error.to_string()))?
            .map(|record| record.tenant)
            .is_none()
        {
            return Ok(());
        }
        let token = tenant_id.to_string();
        let Some(active) = self.apple_active(env, tenant) else {
            return Ok(());
        };
        let role = active.access.get(&actor).copied();
        let path = format!(
            "/enroll/{token}/apple/profile{}",
            if shared { "?user=shared" } else { "" }
        );
        let downloaded = self.apple_get_as(env, replica, &path, &credential).await?;
        let refused = if !active.extras.apple {
            Some((403, "enrollment-disabled", "apple-enrollment-disabled"))
        } else if role.is_none() {
            Some((403, "not-granted", "apple-enroll-not-granted"))
        } else if shared && role != Some(Role::Administrator) {
            Some((403, "shared-needs-manage", "apple-enroll-not-granted"))
        } else {
            None
        };
        if let Some((status, code, label)) = refused {
            if downloaded.status != status || downloaded.code().as_deref() != Some(code) {
                return Err(Failure::new(
                    "apple-enrollment",
                    format!(
                        "{actor:?} ({role:?}) downloading a profile (shared: {shared}) expected {status} {code}, got {}",
                        downloaded.describe()
                    ),
                ));
            }
            env.observe.cover(label);
            return Ok(());
        }
        if downloaded.status != 200 {
            return Err(Failure::new(
                "apple-enrollment",
                format!(
                    "{actor:?} ({role:?}) couldn't download a profile: {}",
                    downloaded.describe()
                ),
            ));
        }
        let (service, challenge) = profile_service(&downloaded.body)?;
        let mut fake = match existing {
            Some(index) => env.tenants.at(tenant).devices[index].clone(),
            None => self.apple_new_device(env)?,
        };
        let scep_key = fake.platform.apple().scep_key.clone();
        let attributes = plist_xml(vec![
            ("UDID", text(&fake.platform.apple().udid)),
            ("SERIAL", text(&fake.platform.apple().serial)),
            ("PRODUCT", text("iPhone17,1")),
            ("VERSION", text("22A3354")),
            ("CHALLENGE", text(&challenge)),
        ]);
        let signed = apple_certs::cms_sign_with_attributes(
            &attributes,
            &fake.platform.apple().identity,
            &maker().identity_key,
            &[],
            true,
        )
        .map_err(|error| Failure::new("setup", format!("signing attributes: {error}")))?;
        let answered = self
            .apple_send(
                env,
                replica,
                Method::POST,
                &service,
                vec![("content-type", "application/pkcs7-signature".to_owned())],
                Some(signed),
            )
            .await?;
        if answered.status != 200 {
            return Err(Failure::new(
                "apple-enrollment",
                format!(
                    "the Profile Service refused a device: {}",
                    answered.describe()
                ),
            ));
        }
        let profile = enrollment_profile(&answered.body)?;
        let now = unix(env.shared.clock.now());
        let temporary = Certificate::self_signed_ca(
            &mut self.apple_rng(env),
            &scep_key,
            "scep-device",
            now - 60,
            now + 3600,
        )
        .map_err(|error| Failure::new("setup", format!("SCEP certificate: {error}")))?;
        let other = (replica + 1) % env.replicas.count();
        if twist == ScepTwist::WrongChallenge {
            let wrong = format!("wrong-{:016x}", self.apple_random(env));
            let issued = self
                .apple_scep(env, replica, &profile, &scep_key, &temporary, &wrong)
                .await?;
            if issued.is_some() {
                return Err(Failure::new(
                    "single-use",
                    "SCEP issued a certificate for a made-up challenge",
                ));
            }
            env.observe.cover("scep-wrong-challenge-refused");
        }
        let certificate = if twist == ScepTwist::Concurrent {
            let (one, two) = tokio::join!(
                self.apple_scep(
                    env,
                    replica,
                    &profile,
                    &scep_key,
                    &temporary,
                    &profile.challenge
                ),
                self.apple_scep(
                    env,
                    other,
                    &profile,
                    &scep_key,
                    &temporary,
                    &profile.challenge
                ),
            );
            let issued: Vec<Certificate> = [one?, two?].into_iter().flatten().collect();
            if issued.len() != 1 {
                return Err(Failure::new(
                    "single-use",
                    format!(
                        "two racing SCEP requests with one challenge got {} certificates",
                        issued.len()
                    ),
                ));
            }
            env.observe.cover("scep-concurrent");
            issued.into_iter().next()
        } else {
            self.apple_scep(
                env,
                replica,
                &profile,
                &scep_key,
                &temporary,
                &profile.challenge,
            )
            .await?
        };
        let Some(certificate) = certificate else {
            return Err(Failure::new(
                "apple-scep",
                "SCEP refused the challenge the Profile Service just issued",
            ));
        };
        if twist == ScepTwist::Replay {
            let again = self
                .apple_scep(
                    env,
                    other,
                    &profile,
                    &scep_key,
                    &temporary,
                    &profile.challenge,
                )
                .await?;
            if again.is_some() {
                return Err(Failure::new(
                    "single-use",
                    "SCEP accepted a challenge that was already used",
                ));
            }
            env.observe.cover("scep-challenge-reused-refused");
        }
        fake.platform.apple_mut().certificate = certificate;
        let index = match existing {
            Some(index) => {
                env.tenants.at_mut(tenant).devices[index]
                    .platform
                    .apple_mut()
                    .certificate = fake.platform.apple().certificate.clone();
                index
            }
            None => {
                env.tenants.at_mut(tenant).devices.push(fake);
                env.tenants.at(tenant).devices.len() - 1
            }
        };
        if stage == Stage::Certificate && existing.is_none() {
            env.observe.cover("apple-certified");
            return Ok(());
        }
        let user = (!shared).then_some(actor);
        if !self
            .apple_authenticate(
                env,
                services,
                replica,
                tenant,
                index,
                user,
                active.max_devices,
            )
            .await?
        {
            return Ok(());
        }
        if stage != Stage::Enrolled {
            return Ok(());
        }
        self.apple_token_update_at(env, replica, tenant, index)
            .await?;
        self.apple_session(env, replica, tenant, index, Answer::Acknowledged)
            .await?;
        env.observe.cover(if shared {
            "apple-enrolled-shared"
        } else {
            "apple-enrolled"
        });
        Ok(())
    }

    /// The device authenticates with its newest certificate. Returns whether
    /// the server took it; refusing is right only when the tenant is full.
    #[expect(
        clippy::too_many_arguments,
        reason = "each collaborator is passed explicitly, so the step names what it reads and writes"
    )]
    pub(super) async fn apple_authenticate(
        &mut self,
        env: &mut Env,
        services: &mut ServicesWorld,
        replica: usize,
        tenant: usize,
        index: usize,
        user: Option<Actor>,
        max_devices: Option<u32>,
    ) -> Result<bool, Failure> {
        let device = env.tenants.at(tenant).devices[index].clone();
        let before = env
            .tenants
            .at(tenant)
            .devices
            .iter()
            .filter(|device| device.counted())
            .count();
        let full = !device.counted() && max_devices.is_some_and(|max| before >= max as usize);
        let limited = !device.counted()
            && !full
            && services.refused_by_allowance(env, tenant, replica).await?;
        let reply = self
            .apple_checkin(
                env,
                replica,
                &device,
                "Authenticate",
                vec![
                    ("DeviceName", text(&device.platform.apple().udid)),
                    ("Model", text("iPhone17,1")),
                    ("ModelName", text("iPhone")),
                    ("OSVersion", text("18.0")),
                    ("BuildVersion", text("22A3354")),
                    ("ProductName", text("iPhone")),
                    ("SerialNumber", text(&device.platform.apple().serial)),
                    ("Topic", text(APPLE_TOPIC)),
                ],
            )
            .await?;
        if full {
            if reply.status != 403 || reply.code().as_deref() != Some("device-limit-reached") {
                return Err(Failure::new(
                    "max-devices",
                    format!(
                        "an Apple device authenticated past max_devices ({before} counted, max {max_devices:?}): {}",
                        reply.describe()
                    ),
                ));
            }
            env.observe.cover("apple-max-devices-reached");
            return Ok(false);
        }
        if limited {
            if reply.status != 403 || reply.code().as_deref() != Some("device-limit-reached") {
                return Err(Failure::new(
                    "free-devices",
                    format!(
                        "an Apple device authenticated past the Cloud Services allowance ({before} counted): {}",
                        reply.describe()
                    ),
                ));
            }
            env.observe.cover("enrollment-limit-reached");
            return Ok(false);
        }
        if reply.status != 200 {
            return Err(Failure::new(
                "apple-enrollment",
                format!(
                    "Authenticate returned {} ({before} counted, max {max_devices:?})",
                    reply.describe()
                ),
            ));
        }
        let tenant_id = env.tenants.at(tenant).id.clone();
        let record = env
            .shared
            .depot
            .device_list_all(
                &tenant_id,
                DeviceListFilter {
                    platform: Some(DevicePlatform::Apple),
                    mode: None,
                    state: None,
                    search: Some(device.platform.apple().udid.clone()),
                    limit: 100,
                    cursor: None,
                },
            )
            .await
            .map_err(|error| Failure::new("setup", error.to_string()))?
            .items
            .into_iter()
            .find(|stored| {
                stored
                    .apple()
                    .is_some_and(|apple| apple.udid == device.platform.apple().udid)
            })
            .ok_or_else(|| {
                Failure::new("apple-enrollment", "an authenticated device has no row")
            })?;
        if let Some(previous) = device.server.as_ref().map(|server| server.id.clone()) {
            if previous != record.id.to_string() {
                return Err(Failure::new(
                    "one-device-per-udid",
                    format!(
                        "UDID {} was {previous} and is now {}",
                        device.platform.apple().udid,
                        record.id
                    ),
                ));
            }
            env.observe.cover("apple-reenrolled");
        }
        let stored = &mut env.tenants.at_mut(tenant).devices[index];
        stored.server = Some(ServerDevice {
            id: record.id.to_string(),
            state: DeviceState::Enrolling,
            user,
            checked_in: true,
        });
        let apple = stored.platform.apple_mut();
        apple.registered_push = false;
        apple.supervised = None;
        apple.checked_out = false;
        env.observe.cover("apple-authenticated");
        Ok(true)
    }

    pub(super) async fn apple_token_update(
        &mut self,
        env: &mut Env,
        replica: usize,
        tenant: usize,
        device: usize,
    ) -> Result<(), Failure> {
        let Some(tenant) = self.apple_tenant(env, tenant) else {
            return Ok(());
        };
        let Some(index) = self.apple_device(env, tenant, device) else {
            return Ok(());
        };
        self.apple_token_update_at(env, replica, tenant, index)
            .await?;
        Ok(())
    }

    /// The device registers its push token. Only a device the server holds
    /// with a live certificate may.
    pub(super) async fn apple_token_update_at(
        &mut self,
        env: &mut Env,
        replica: usize,
        tenant: usize,
        index: usize,
    ) -> Result<(), Failure> {
        let device = env.tenants.at(tenant).devices[index].clone();
        let reply = self
            .apple_checkin(
                env,
                replica,
                &device,
                "TokenUpdate",
                vec![
                    ("Topic", text(APPLE_TOPIC)),
                    (
                        "Token",
                        plist::Value::Data(device.platform.apple().push_token.clone()),
                    ),
                    (
                        "PushMagic",
                        text(&format!("magic-{}", device.platform.apple().udid)),
                    ),
                ],
            )
            .await?;
        let accepted = !device.platform.apple().checked_out
            && matches!(
                device.state(),
                Some(DeviceState::Enrolling | DeviceState::Enrolled | DeviceState::Unenrolling)
            );
        if !accepted {
            if (200..300).contains(&reply.status) {
                return Err(Failure::new(
                    "retired-device",
                    format!(
                        "a {:?} device (checked out: {}) registered a push token: {}",
                        device.state(),
                        device.platform.apple().checked_out,
                        reply.describe()
                    ),
                ));
            }
            env.observe.cover("apple-token-update-refused");
            return Ok(());
        }
        if reply.status != 200 {
            return Err(Failure::new(
                "apple-check-in",
                format!(
                    "TokenUpdate from a {:?} device returned {}",
                    device.state(),
                    reply.describe()
                ),
            ));
        }
        let stored = &mut env.tenants.at_mut(tenant).devices[index];
        stored.platform.apple_mut().registered_push = true;
        if let Some(server) = stored.server.as_mut() {
            server.checked_in = true;
            if server.state == DeviceState::Enrolling {
                server.state = DeviceState::Enrolled;
            }
        }
        complete_syncs(stored);
        Ok(())
    }
}
