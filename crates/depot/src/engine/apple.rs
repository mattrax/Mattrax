use super::devices::apply_change;
use super::*;
use crate::apple::fact_changes;
use crate::device::{
    Apple, AppleFacts, Device, DeviceChange, DeviceGrant, DeviceState, EnrolledUser, Platform,
};
use crate::machines::device as machine;
use mttx_authz::{
    ApnsWrite, Device as DevicePrincipal, DeviceProtocol, Grant, Granted, Server, Sweep, System,
    Tenant,
};
use mttx_domain::DevicePlatform;
use mttx_domain::audit::{AuditData, CheckinMessage, DeclarationChange, Outcome};

pub(super) fn apple_fields(device: &mut Device) -> Result<&mut Apple, Error> {
    device
        .apple_mut()
        .ok_or_else(|| Error::data("device change applies to Apple devices only"))
}

sql_row! {
    struct AppleCertificateRow {
        id: CertificateId,
        tenant_id: TenantId,
        device_id: Option<DeviceId>,
        serial: String,
        issuer_id: String,
        certificate_chain_pem: String,
        issued_at: Timestamp,
        expires_at: Timestamp,
        revoked_at: Option<Timestamp>,
        udid: String,
        serial_number: String,
        enrolled_user: Option<Json<EnrolledUser>>,
    }
}

impl From<AppleCertificateRow> for AppleIssuedCertificateRecord {
    fn from(row: AppleCertificateRow) -> Self {
        Self {
            id: row.id,
            tenant_id: row.tenant_id,
            device_id: row.device_id,
            serial: row.serial,
            issuer_id: row.issuer_id,
            certificate_chain_pem: row.certificate_chain_pem,
            issued_at: row.issued_at,
            expires_at: row.expires_at,
            revoked_at: row.revoked_at,
            binding: AppleCertificateBinding {
                enrolled_user: row.enrolled_user.map(|Json(user)| user),
                udid: row.udid,
                serial_number: row.serial_number,
            },
        }
    }
}

sql_row! {
    struct AppleApnsRow {
        id: ApnsId,
        tenant_id: TenantId,
        apple_id: String,
        encrypted_key: String,
        state: String,
        csr_der: Option<Vec<u8>>,
        plist: Option<Vec<u8>>,
        certificate_pem: Option<String>,
        topic: Option<String>,
        fingerprint: Option<String>,
        not_before: Option<Timestamp>,
        not_after: Option<Timestamp>,
        imported_by: Option<Json<Actor>>,
        imported_at: Option<Timestamp>,
        created_by: Json<Actor>,
        created_at: Timestamp,
    }
}

impl TryFrom<AppleApnsRow> for AppleApnsRecord {
    type Error = Error;

    fn try_from(row: AppleApnsRow) -> Result<Self, Error> {
        let state = match row.state.as_str() {
            "signed" => ApnsState::Signed {
                csr_der: row
                    .csr_der
                    .ok_or_else(|| Error::data("signed APNs request has no CSR"))?,
                plist: row
                    .plist
                    .ok_or_else(|| Error::data("signed APNs request has no plist"))?,
            },
            "imported" => ApnsState::Imported(ApnsCertificate {
                certificate_pem: row
                    .certificate_pem
                    .ok_or_else(|| Error::data("imported APNs certificate has no PEM"))?,
                topic: row
                    .topic
                    .ok_or_else(|| Error::data("imported APNs certificate has no topic"))?,
                fingerprint: row
                    .fingerprint
                    .ok_or_else(|| Error::data("imported APNs certificate has no fingerprint"))?,
                not_before: row
                    .not_before
                    .ok_or_else(|| Error::data("imported APNs certificate has no start"))?,
                not_after: row
                    .not_after
                    .ok_or_else(|| Error::data("imported APNs certificate has no expiry"))?,
                imported_by: row
                    .imported_by
                    .ok_or_else(|| Error::data("imported APNs certificate has no importer"))?
                    .0,
                imported_at: row
                    .imported_at
                    .ok_or_else(|| Error::data("imported APNs certificate has no import time"))?,
            }),
            other => return Err(Error::data(format!("invalid APNs state '{other}'"))),
        };
        Ok(Self {
            id: row.id,
            tenant_id: row.tenant_id,
            apple_id: row.apple_id,
            encrypted_key: row.encrypted_key,
            created_by: row.created_by.0,
            created_at: row.created_at,
            state,
        })
    }
}

pub(super) async fn load_apple_user_channel<E>(
    executor: E,
    tenant: &TenantId,
    device_id: &DeviceId,
    user_id: &str,
) -> Result<Option<AppleUserChannelRecord>, Error>
where
    E: mttx_sql::Executor,
{
    mttx_sql::query(format!(
        "SELECT {} FROM apple_user_channels WHERE tenant_id = ? AND device_id = ? AND user_id = ?",
        AppleUserChannelRecord::COLUMNS
    ))
    .bind(tenant)
    .bind(device_id)
    .bind(user_id)
    .fetch_optional(executor)
    .await
    .map_err(Error::from)
}

pub(super) async fn load_apple_certificate<E>(
    executor: E,
    tenant: &TenantId,
    id: &CertificateId,
) -> Result<Option<AppleIssuedCertificateRecord>, Error>
where
    E: mttx_sql::Executor,
{
    let row = mttx_sql::query(format!(
        "SELECT {} FROM apple_issued_certificates WHERE tenant_id = ? AND id = ?",
        AppleCertificateRow::COLUMNS
    ))
    .bind(tenant)
    .bind(id)
    .fetch_optional::<AppleCertificateRow>(executor)
    .await?;
    Ok(row.map(AppleIssuedCertificateRecord::from))
}

pub(super) async fn load_apple_apns_request<E>(
    executor: E,
    tenant: &TenantId,
    id: &ApnsId,
) -> Result<Option<AppleApnsRecord>, Error>
where
    E: mttx_sql::Executor,
{
    let row = mttx_sql::query(format!(
        "SELECT {} FROM apple_apns_requests WHERE tenant_id = ? AND id = ?",
        AppleApnsRow::COLUMNS
    ))
    .bind(tenant)
    .bind(id)
    .fetch_optional::<AppleApnsRow>(executor)
    .await?;
    row.map(AppleApnsRecord::try_from).transpose()
}

impl Depot {
    /// Records an Apple user channel for the grant's device. The check-in is recorded in the same transaction.
    pub async fn apple_user_channel_upsert(
        &self,
        grant: &DeviceGrant,
        channel: NewAppleUserChannel,
    ) -> Result<AppleUserChannelRecord, Error> {
        op("upsert Apple user channel", async {
            let tenant = grant.tenant();
            let device_id = grant.scope().resource().id.clone();
            let sql = format!(
                "INSERT INTO apple_user_channels
            (tenant_id, device_id, user_id, user_short_name,
             user_long_name, topic, push_token, push_magic, configured, updated_at,
             created_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?){}",
                self.pool.dialect().upsert(
                    "tenant_id, device_id, user_id",
                    &[
                        "user_short_name",
                        "user_long_name",
                        "topic",
                        "push_token",
                        "push_magic",
                        "configured",
                        "updated_at",
                    ],
                )
            );
            let mut tx = begin_tx(&self.pool).await?;
            mttx_sql::query(sql.as_str())
                .bind(tenant)
                .bind(&device_id)
                .bind(&channel.user_id)
                .bind(channel.user_short_name.as_deref())
                .bind(channel.user_long_name.as_deref())
                .bind(channel.topic.as_deref())
                .bind(channel.push_token.as_deref())
                .bind(channel.push_magic.as_deref())
                .bind(channel.configured)
                .bind(channel.now)
                .bind(channel.now)
                .execute(&mut tx)
                .await?;
            let record = load_apple_user_channel(&mut tx, tenant, &device_id, &channel.user_id)
                .await?
                .ok_or_else(|| Error::data("user channel disappeared"))?;
            self.record(
                &mut tx,
                grant,
                Outcome::Success,
                AuditData::DeviceCheckin {
                    device: device_id,
                    platform: DevicePlatform::Apple,
                    message: CheckinMessage::AppleTokenUpdate,
                },
            )
            .await?;
            tx.commit().await?;
            Ok(record)
        })
        .await
    }

    pub async fn device_by_certificate(
        &self,
        certificate_id: &CertificateId,
    ) -> Result<Option<Device>, Error> {
        op("get device by certificate", async {
            let sql = format!(
                "SELECT {columns} FROM devices
         WHERE platform = 'apple' AND certificate_id = ? LIMIT 1",
                columns = DeviceRow::COLUMNS
            );
            mttx_sql::query(sql.as_str())
                .bind(certificate_id)
                .fetch_optional::<DeviceRow>(&self.pool)
                .await?
                .map(Device::try_from)
                .transpose()
        })
        .await
    }

    /// The device a Mattrax Authenticate from `udid` enrolls: the one that already holds the UDID in the tenant, if any.
    pub async fn apple_device_id_for_udid(
        &self,
        tenant: &TenantId,
        udid: &str,
    ) -> Result<Option<DeviceId>, Error> {
        op("get Apple device id by UDID", async {
            Ok(load_device_by_udid(&self.pool, tenant, udid)
                .await?
                .map(|device| device.id))
        })
        .await
    }

    /// Authenticates an Apple device in the grant's tenant. The grant's device is the one the
    /// Authenticate enrolls: a new device takes its ID, and a known UDID must already be it.
    /// Records the check-in and `device.enrolled` in the enrollment's transaction.
    pub async fn apple_device_authenticate(
        &self,
        grant: &Grant<DeviceProtocol, Tenant, DevicePrincipal>,
        input: AppleAuthenticateInput,
    ) -> Result<AppleAuthenticateOutcome, Error> {
        op("authenticate Apple device", async {
            let tenant = grant.tenant();
            let device_id = grant.principal().device.clone();
            let lock = self.pool.dialect().lock();
            let mut tx = begin_tx(&self.pool).await?;
            let tenant_sql = format!("SELECT 1 FROM tenants WHERE id = ?{lock}");
            mttx_sql::query(tenant_sql.as_str())
                .bind(tenant)
                .fetch_optional::<(i64,)>(&mut tx)
                .await?;
            let certificate = load_apple_certificate(&mut tx, tenant, &input.certificate_id)
                .await?
                .ok_or_else(|| Error::data("certificate does not exist"))?;
            let existing = load_device_by_udid(&mut tx, tenant, &input.udid).await?;
            if existing
                .as_ref()
                .is_some_and(|device| device.id != device_id)
            {
                return Err(Error::data("Apple device changed concurrently"));
            }
            if let Some(bound) = &certificate.device_id
                && existing.as_ref().is_none_or(|device| device.id != *bound)
            {
                return Ok(AppleAuthenticateOutcome::CertificateBoundToAnotherDevice);
            }
            let known_serial = existing
                .as_ref()
                .and_then(Device::apple)
                .and_then(|apple| apple.facts.serial_number.as_deref());
            if known_serial.is_some_and(|serial| Some(serial) != input.serial_number.as_deref()) {
                return Ok(AppleAuthenticateOutcome::SerialNumberMismatch);
            }
            let already_active = existing
                .as_ref()
                .is_some_and(|device| device.state.is_active());
            if input.tenant_max_devices.is_some() {
                let counted = count_tenant_devices(&mut tx, tenant).await?;
                if !crate::admit(already_active, counted, input.tenant_max_devices) {
                    return Ok(AppleAuthenticateOutcome::DeviceLimitReached);
                }
            }
            let apple = Apple {
                udid: input.udid.clone(),
                certificate_id: Some(input.certificate_id.clone()),
                facts: AppleFacts {
                    device_name: input.device_name.clone(),
                    model: input.model.clone(),
                    model_identifier: input.model_identifier.clone(),
                    product_name: input.product_name.clone(),
                    os_version: input.os_version.clone(),
                    build_version: input.build_version.clone(),
                    serial_number: input.serial_number.clone(),
                    supervised: None,
                },
                topic: None,
                push_token: None,
                push_magic: None,
                unlock_token: None,
                bootstrap_token: None,
                last_woken_at: None,
            };
            let is_new = existing.is_none();
            let mut device = match existing {
                Some(mut device) => {
                    machine::step(&mut device, machine::Event::AuthenticateApple, input.now)
                        .map_err(|_| Error::data("Apple re-authentication was refused"))?;
                    device.platform = Platform::Apple(apple);
                    device
                }
                None => {
                    let (state, unenroll_resume) =
                        machine::start(machine::Event::AuthenticateApple, input.now)
                            .map_err(|_| Error::data("Apple authentication was refused"))?;
                    Device {
                        tenant_id: tenant.clone(),
                        id: device_id.clone(),
                        state,
                        unenroll_resume,
                        version: 0,
                        manifest_token: None,
                        enrolled_user: None,
                        enrolled_at: input.now,
                        last_check_in_at: None,
                        platform: Platform::Apple(apple),
                    }
                }
            };
            device.enrolled_user = certificate.binding.enrolled_user.clone();
            device.enrolled_at = input.now;
            device.manifest_token = None;
            device.last_check_in_at = Some(input.now);
            if is_new {
                insert_device(&mut tx, &device).await?;
            } else {
                write_device(&mut tx, &mut device).await?;
            }
            mttx_sql::query(
                "UPDATE apple_issued_certificates SET device_id = ?
         WHERE tenant_id = ? AND id = ?",
            )
            .bind(device.id.as_str())
            .bind(tenant)
            .bind(input.certificate_id)
            .execute(&mut tx)
            .await?;
            self.record(
                &mut tx,
                grant,
                Outcome::Success,
                AuditData::DeviceCheckin {
                    device: device.id.clone(),
                    platform: DevicePlatform::Apple,
                    message: CheckinMessage::AppleAuthenticate,
                },
            )
            .await?;
            self.record(
                &mut tx,
                grant,
                Outcome::Success,
                AuditData::DeviceEnrolled {
                    device: device.id.clone(),
                    platform: DevicePlatform::Apple,
                    user: enrolled_user_label(device.enrolled_user.as_ref()),
                },
            )
            .await?;
            tx.commit().await?;
            Ok(AppleAuthenticateOutcome::Authenticated(Box::new(device)))
        })
        .await
    }

    /// Records the device's push token. Returns `None` when the device can't take a token now.
    /// The check-in is recorded in the same transaction.
    pub async fn apple_device_token_update(
        &self,
        grant: &DeviceGrant,
        input: AppleTokenUpdateInput,
    ) -> Result<Option<Device>, Error> {
        op("update Apple device token", async {
            let mut tx = begin_tx(&self.pool).await?;
            let Some(mut device) =
                load_device(&mut tx, grant.tenant(), &grant.scope().resource().id)
                    .await?
                    .filter(|device| device.apple().is_some())
            else {
                return Ok(None);
            };
            let was_enrolling = device.state == DeviceState::Enrolling;
            if machine::step(&mut device, machine::Event::TokenUpdate, input.now).is_err() {
                return Ok(None);
            }
            let apple = apple_fields(&mut device)?;
            apple.topic = Some(input.topic);
            apple.push_token = Some(input.token);
            apple.push_magic = Some(input.push_magic);
            if let Some(token) = input.unlock_token {
                apple.unlock_token = Some(token);
            }
            if was_enrolling {
                device.enrolled_at = input.now;
            }
            device.last_check_in_at = Some(input.now);
            write_device(&mut tx, &mut device).await?;
            self.record(
                &mut tx,
                grant,
                Outcome::Success,
                AuditData::DeviceCheckin {
                    device: device.id.clone(),
                    platform: DevicePlatform::Apple,
                    message: CheckinMessage::AppleTokenUpdate,
                },
            )
            .await?;
            tx.commit().await?;
            Ok(Some(device))
        })
        .await
    }

    /// Checks an Apple device out of management. Clears its push channel and revokes its
    /// certificates in the same transaction, and records the check-in and, when the device
    /// leaves management, `device.unenrolled`. Returns `None` when the device can't check out now.
    pub async fn apple_device_checkout(
        &self,
        grant: &DeviceGrant,
        now: Timestamp,
    ) -> Result<Option<Device>, Error> {
        op("checkout Apple device", async {
            let tenant = grant.tenant();
            let device_id = grant.scope().resource().id.clone();
            let mut tx = begin_tx(&self.pool).await?;
            let Some(mut device) = load_device(&mut tx, tenant, &device_id)
                .await?
                .filter(|device| device.apple().is_some())
            else {
                return Ok(None);
            };
            let was = device.state;
            if machine::step(&mut device, machine::Event::Checkout, now).is_err() {
                return Ok(None);
            }
            let apple = apple_fields(&mut device)?;
            apple.topic = None;
            apple.push_token = None;
            apple.push_magic = None;
            apple.unlock_token = None;
            device.last_check_in_at = Some(now);
            write_device(&mut tx, &mut device).await?;
            mttx_sql::query(
                "UPDATE apple_issued_certificates SET revoked_at = ?
         WHERE tenant_id = ? AND device_id = ? AND revoked_at IS NULL",
            )
            .bind(now)
            .bind(tenant)
            .bind(device_id.as_str())
            .execute(&mut tx)
            .await?;
            self.record(
                &mut tx,
                grant,
                Outcome::Success,
                AuditData::DeviceCheckin {
                    device: device_id.clone(),
                    platform: DevicePlatform::Apple,
                    message: CheckinMessage::AppleCheckOut,
                },
            )
            .await?;
            if was != DeviceState::Unenrolled {
                self.record(
                    &mut tx,
                    grant,
                    Outcome::Success,
                    AuditData::DeviceUnenrolled {
                        device: device_id,
                        platform: DevicePlatform::Apple,
                        reason: Some("checked out".to_owned()),
                    },
                )
                .await?;
            }
            tx.commit().await?;
            Ok(Some(device))
        })
        .await
    }

    /// Applies a data-only change the device reported in a check-in, and records the check-in
    /// with it in one transaction. Facts that differ record `device.sync`, and declaration
    /// changes record `device.declaration_status`. Returns `None` when the device is gone.
    pub async fn apple_device_change(
        &self,
        grant: &DeviceGrant,
        checkin: CheckinMessage,
        change: DeviceChange,
        declarations: Vec<DeclarationChange>,
        now: Timestamp,
    ) -> Result<Option<Device>, Error> {
        op("record Apple device check-in", async {
            let device_id = grant.scope().resource().id.clone();
            let mut tx = begin_tx(&self.pool).await?;
            let Some(mut device) = load_device(&mut tx, grant.tenant(), &device_id)
                .await?
                .filter(|device| device.apple().is_some())
            else {
                return Ok(None);
            };
            let facts_changed = match &change {
                DeviceChange::AppleFacts(after) => device
                    .apple()
                    .map(|apple| fact_changes(&apple.facts, after))
                    .unwrap_or_default(),
                _ => Vec::new(),
            };
            apply_change(&mut device, change, now)?;
            write_device(&mut tx, &mut device).await?;
            self.record(
                &mut tx,
                grant,
                Outcome::Success,
                AuditData::DeviceCheckin {
                    device: device_id.clone(),
                    platform: DevicePlatform::Apple,
                    message: checkin,
                },
            )
            .await?;
            if !facts_changed.is_empty() {
                self.record(
                    &mut tx,
                    grant,
                    Outcome::Success,
                    AuditData::DeviceSync {
                        device: device_id.clone(),
                        platform: DevicePlatform::Apple,
                        applied: 0,
                        failures: Vec::new(),
                        facts: facts_changed,
                    },
                )
                .await?;
            }
            if !declarations.is_empty() {
                self.record(
                    &mut tx,
                    grant,
                    Outcome::Success,
                    AuditData::DeviceDeclarationStatus {
                        device: device_id,
                        changes: declarations,
                    },
                )
                .await?;
            }
            tx.commit().await?;
            Ok(Some(device))
        })
        .await
    }

    /// Apple devices with a due action or unenroll whose last push is older than cutoff.
    pub async fn apple_push_due(
        &self,
        _grant: &Grant<Sweep, Server, System>,
        cutoff: Timestamp,
        limit: u32,
    ) -> Result<Vec<(TenantId, Device)>, Error> {
        op("list due Apple pushes", async {
            let sql = format!(
                "SELECT {columns} FROM devices d
             WHERE d.platform = 'apple'
               AND d.state IN ('enrolling', 'enrolled', 'unenrolling')
               AND (
                 d.state = 'unenrolling'
                 OR EXISTS (
                   SELECT 1 FROM device_actions a
                   WHERE a.tenant_id = d.tenant_id AND a.device_id = d.id
                     AND a.state IN ('queued', 'delivered')
                 )
               )
             ORDER BY d.tenant_id, d.id",
                columns = DeviceRow::COLUMNS
            );
            let rows = mttx_sql::query(sql.as_str())
                .fetch_all::<DeviceRow>(&self.pool)
                .await?;
            let mut due = Vec::new();
            for row in rows {
                let device = Device::try_from(row)?;
                let Some(apple) = device.apple() else {
                    continue;
                };
                if apple.push().is_none() {
                    continue;
                }
                if apple.last_woken_at.is_some_and(|at| at > cutoff) {
                    continue;
                }
                due.push((device.tenant_id.clone(), device));
                if due.len() >= usize::try_from(limit).unwrap_or(usize::MAX) {
                    break;
                }
            }
            Ok(due)
        })
        .await
    }

    pub async fn apple_user_channel_list(
        &self,
        tenant: &TenantId,
        device_id: &DeviceId,
    ) -> Result<Vec<AppleUserChannelRecord>, Error> {
        op("list Apple user channels", async {
            let sql = format!(
                "SELECT {columns} FROM apple_user_channels
         WHERE tenant_id = ? AND device_id = ? ORDER BY user_id ASC",
                columns = AppleUserChannelRecord::COLUMNS
            );
            let rows = mttx_sql::query(sql.as_str())
                .bind(tenant)
                .bind(Text(device_id.clone()))
                .fetch_all::<AppleUserChannelRecord>(&self.pool)
                .await?;
            Ok(rows)
        })
        .await
    }

    pub async fn apple_user_channel_clear_push(
        &self,
        tenant: &TenantId,
        device_id: &DeviceId,
        user_id: &str,
    ) -> Result<bool, Error> {
        op("clear Apple user channel push", async {
            let result = mttx_sql::query(
                "UPDATE apple_user_channels SET topic = NULL, push_token = NULL, push_magic = NULL
         WHERE tenant_id = ? AND device_id = ? AND user_id = ?",
            )
            .bind(tenant)
            .bind(Text(device_id.clone()))
            .bind(user_id)
            .execute(&self.pool)
            .await?;
            Ok(result.rows_affected() > 0)
        })
        .await
    }

    /// The tenant's current CA: the one with the highest generation.
    pub async fn apple_ca_current(
        &self,
        tenant: &TenantId,
    ) -> Result<Option<AppleCaRecord>, Error> {
        op("get current Apple CA", async {
            let sql = format!(
                "SELECT {columns} FROM apple_ca
         WHERE tenant_id = ? ORDER BY generation DESC LIMIT 1",
                columns = AppleCaRecord::COLUMNS
            );
            let row = mttx_sql::query(sql.as_str())
                .bind(tenant)
                .fetch_optional::<AppleCaRecord>(&self.pool)
                .await?;
            Ok(row)
        })
        .await
    }

    pub async fn apple_ca_history(&self, tenant: &TenantId) -> Result<Vec<AppleCaRecord>, Error> {
        op("list Apple CA history", async {
            let sql = format!(
                "SELECT {columns} FROM apple_ca
         WHERE tenant_id = ? ORDER BY generation DESC, issuer_id ASC",
                columns = AppleCaRecord::COLUMNS
            );
            let rows = mttx_sql::query(sql.as_str())
                .bind(tenant)
                .fetch_all::<AppleCaRecord>(&self.pool)
                .await?;
            Ok(rows)
        })
        .await
    }

    /// Add a CA generation. A generation that already exists is reported as a
    /// concurrent change; nothing is stored.
    pub async fn apple_ca_add(&self, ca: NewAppleCa) -> Result<AppleCaRecord, Error> {
        op("add Apple CA", async {
            mttx_sql::query(
                "INSERT INTO apple_ca
            (tenant_id, issuer_id, generation, cert_pem, key_storage_key, created_at, not_after)
         VALUES (?, ?, ?, ?, ?, ?, ?)",
            )
            .bind(&ca.tenant_id)
            .bind(&ca.issuer_id)
            .bind(ca.generation)
            .bind(&ca.cert_pem)
            .bind(&ca.key_storage_key)
            .bind(ca.created_at)
            .bind(ca.not_after)
            .execute(&self.pool)
            .await
            .map_err(|error| match error.kind() {
                mttx_sql::ErrorKind::UniqueViolation => {
                    Error::data("Apple CA generation changed concurrently")
                }
                _ => error.into(),
            })?;
            Ok(AppleCaRecord {
                tenant_id: ca.tenant_id,
                issuer_id: ca.issuer_id,
                generation: ca.generation,
                cert_pem: ca.cert_pem,
                key_storage_key: ca.key_storage_key,
                created_at: ca.created_at,
                not_after: ca.not_after,
            })
        })
        .await
    }

    pub async fn apple_certificate_create(
        &self,
        cert: NewAppleIssuedCertificate,
    ) -> Result<AppleIssuedCertificateRecord, Error> {
        op("create Apple certificate", async {
            let record = AppleIssuedCertificateRecord {
                id: cert.id,
                tenant_id: cert.tenant_id,
                device_id: cert.device_id,
                serial: cert.serial,
                issuer_id: cert.issuer_id,
                certificate_chain_pem: cert.certificate_chain_pem,
                issued_at: cert.issued_at,
                expires_at: cert.expires_at,
                revoked_at: None,
                binding: cert.binding,
            };
            mttx_sql::query(
                "INSERT INTO apple_issued_certificates
            (id, tenant_id, device_id, serial, issuer_id, certificate_chain_pem,
             issued_at, expires_at, revoked_at, udid, serial_number, enrolled_user)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, NULL, ?, ?, ?)",
            )
            .bind(&record.id)
            .bind(&record.tenant_id)
            .bind(record.device_id.clone())
            .bind(&record.serial)
            .bind(&record.issuer_id)
            .bind(&record.certificate_chain_pem)
            .bind(record.issued_at)
            .bind(record.expires_at)
            .bind(&record.binding.udid)
            .bind(&record.binding.serial_number)
            .bind(record.binding.enrolled_user.clone().map(Json))
            .execute(&self.pool)
            .await?;
            Ok(record)
        })
        .await
    }

    pub async fn apple_certificate_find_by_serial(
        &self,
        serial: &str,
    ) -> Result<Option<AppleIssuedCertificateRecord>, Error> {
        op("find Apple certificate by serial", async {
            let sql = format!(
                "SELECT {columns} FROM apple_issued_certificates WHERE serial = ?",
                columns = AppleCertificateRow::COLUMNS
            );
            let row = mttx_sql::query(sql.as_str())
                .bind(serial)
                .fetch_optional::<AppleCertificateRow>(&self.pool)
                .await?;
            Ok(row.map(AppleIssuedCertificateRecord::from))
        })
        .await
    }

    pub async fn apple_certificate_get(
        &self,
        tenant: &TenantId,
        id: &CertificateId,
    ) -> Result<Option<AppleIssuedCertificateRecord>, Error> {
        op("get Apple certificate", async {
            load_apple_certificate(&self.pool, tenant, id).await
        })
        .await
    }

    /// Starts an APNs signing request in the grant's tenant and records `apns.request_started`.
    pub async fn apple_apns_request_create(
        &self,
        grant: &Grant<ApnsWrite>,
        request: NewAppleApnsRequest,
    ) -> Result<AppleApnsRecord, Error> {
        op("create Apple APNs request", async {
            let tenant = grant.tenant();
            let created_by = grant.principal().actor().clone();
            let mut tx = begin_tx(&self.pool).await?;
            mttx_sql::query(
                "INSERT INTO apple_apns_requests
                    (id, tenant_id, apple_id, encrypted_key, state, csr_der, plist, created_by, created_at)
                 VALUES (?, ?, ?, ?, 'signed', ?, ?, ?, ?)",
            )
            .bind(&request.id)
            .bind(tenant)
            .bind(request.apple_id.as_str())
            .bind(request.encrypted_key.as_str())
            .bind(request.csr_der.as_slice())
            .bind(request.plist.as_slice())
            .bind(Json(&created_by))
            .bind(request.created_at)
            .execute(&mut tx)
            .await?;
            self.record(&mut tx, grant, Outcome::Success, AuditData::ApnsRequestStarted {})
                .await?;
            tx.commit().await?;
            Ok(AppleApnsRecord {
                id: request.id,
                tenant_id: tenant.clone(),
                apple_id: request.apple_id,
                encrypted_key: request.encrypted_key,
                created_by,
                created_at: request.created_at,
                state: ApnsState::Signed {
                    csr_der: request.csr_der,
                    plist: request.plist,
                },
            })
        })
        .await
    }

    pub async fn apple_apns_request_list(
        &self,
        tenant: &TenantId,
    ) -> Result<Vec<AppleApnsRecord>, Error> {
        op("list Apple APNs requests", async {
            let sql = format!(
                "SELECT {columns} FROM apple_apns_requests
                 WHERE tenant_id = ? ORDER BY created_at DESC, id DESC",
                columns = AppleApnsRow::COLUMNS
            );
            let rows = mttx_sql::query(sql.as_str())
                .bind(tenant)
                .fetch_all::<AppleApnsRow>(&self.pool)
                .await?;
            rows.into_iter().map(AppleApnsRecord::try_from).collect()
        })
        .await
    }

    /// Imports an APNs certificate in the grant's tenant in one transaction, and records
    /// `apns.certificate_imported`. Returns `None` when `Pending` names no signed request of
    /// the tenant, in which case nothing is written.
    pub async fn apple_apns_import(
        &self,
        grant: &Grant<ApnsWrite>,
        source: ApnsImportSource,
        certificate: ApnsCertificate,
    ) -> Result<Option<AppleApnsRecord>, Error> {
        op("import Apple APNs certificate", async {
            let tenant = grant.tenant();
            let imported_by = grant.principal().actor().clone();
            let mut tx = begin_tx(&self.pool).await?;
            let id = match source {
                ApnsImportSource::Pending { id } => {
                    let result = mttx_sql::query(
                        "UPDATE apple_apns_requests SET
                            state = 'imported', csr_der = NULL, plist = NULL,
                            certificate_pem = ?, topic = ?, fingerprint = ?, not_before = ?,
                            not_after = ?, imported_by = ?, imported_at = ?
                         WHERE tenant_id = ? AND id = ? AND state = 'signed'",
                    )
                    .bind(certificate.certificate_pem.as_str())
                    .bind(certificate.topic.as_str())
                    .bind(certificate.fingerprint.as_str())
                    .bind(certificate.not_before)
                    .bind(certificate.not_after)
                    .bind(Json(&imported_by))
                    .bind(certificate.imported_at)
                    .bind(tenant)
                    .bind(id.as_str())
                    .execute(&mut tx)
                    .await?;
                    if result.rows_affected() == 0 {
                        return Ok(None);
                    }
                    id
                }
                ApnsImportSource::OwnKey {
                    id,
                    apple_id,
                    encrypted_key,
                    created_at,
                } => {
                    mttx_sql::query(
                        "INSERT INTO apple_apns_requests
                            (id, tenant_id, apple_id, encrypted_key, state, certificate_pem, topic,
                             fingerprint, not_before, not_after, imported_by, imported_at,
                             created_by, created_at)
                         VALUES (?, ?, ?, ?, 'imported', ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                    )
                    .bind(id.as_str())
                    .bind(tenant)
                    .bind(apple_id.as_str())
                    .bind(encrypted_key.as_str())
                    .bind(certificate.certificate_pem.as_str())
                    .bind(certificate.topic.as_str())
                    .bind(certificate.fingerprint.as_str())
                    .bind(certificate.not_before)
                    .bind(certificate.not_after)
                    .bind(Json(&imported_by))
                    .bind(certificate.imported_at)
                    .bind(Json(&imported_by))
                    .bind(created_at)
                    .execute(&mut tx)
                    .await?;
                    id
                }
            };
            let record = load_apple_apns_request(&mut tx, tenant, &id).await?;
            self.record(
                &mut tx,
                grant,
                Outcome::Success,
                AuditData::ApnsCertificateImported {
                    topic: Some(certificate.topic.clone()),
                    expires_at: Some(certificate.not_after),
                },
            )
            .await?;
            tx.commit().await?;
            Ok(record)
        })
        .await
    }
}

fn enrolled_user_label(user: Option<&EnrolledUser>) -> Option<String> {
    user.map(|user| user.email.clone().unwrap_or_else(|| user.subject.clone()))
}
