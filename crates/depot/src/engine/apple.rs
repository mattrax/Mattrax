use super::*;
use crate::device::{Apple, AppleFacts, Device, DeviceState, EnrolledUser, Platform};
use crate::machines::device as machine;

pub(super) fn apple_fields(device: &mut Device) -> Result<&mut Apple, Error> {
    device
        .apple_mut()
        .ok_or_else(|| Error::data("device change applies to Apple devices only"))
}

sql_row! {
    struct AppleCertificateRow {
        id: String,
        tenant_id: TenantId,
        device_id: Option<String>,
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
    struct AppleApnsRequestRow {
        id: String,
        tenant_id: TenantId,
        apple_id: String,
        encrypted_key: String,
        csr_der: Option<Vec<u8>>,
        state: String,
        plist: Option<Vec<u8>>,
        certificate_pem: Option<String>,
        topic: Option<String>,
        fingerprint: Option<String>,
        not_before: Option<Timestamp>,
        not_after: Option<Timestamp>,
        created_by: Json<Actor>,
        imported_by: Option<Json<Actor>>,
        created_at: Timestamp,
        updated_at: Timestamp,
        completed_at: Option<Timestamp>,
    }
}

impl From<AppleApnsRequestRow> for AppleApnsRequestRecord {
    fn from(row: AppleApnsRequestRow) -> Self {
        Self {
            id: row.id,
            tenant_id: row.tenant_id,
            apple_id: row.apple_id,
            encrypted_key: row.encrypted_key,
            csr_der: row.csr_der,
            state: row.state,
            plist: row.plist,
            certificate_pem: row.certificate_pem,
            topic: row.topic,
            fingerprint: row.fingerprint,
            not_before: row.not_before,
            not_after: row.not_after,
            created_by: row.created_by.0,
            imported_by: row.imported_by.map(|Json(actor)| actor),
            created_at: row.created_at,
            updated_at: row.updated_at,
            completed_at: row.completed_at,
        }
    }
}

pub(super) async fn load_apple_user_channel<E>(
    executor: E,
    tenant: &TenantId,
    device_id: &str,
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
    id: &str,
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
    id: &str,
) -> Result<Option<AppleApnsRequestRecord>, Error>
where
    E: mttx_sql::Executor,
{
    let row = mttx_sql::query(format!(
        "SELECT {} FROM apple_apns_requests WHERE tenant_id = ? AND id = ?",
        AppleApnsRequestRow::COLUMNS
    ))
    .bind(tenant)
    .bind(id)
    .fetch_optional::<AppleApnsRequestRow>(executor)
    .await?;
    Ok(row.map(AppleApnsRequestRecord::from))
}

impl Depot {
    pub async fn apple_user_channel_upsert(
        &self,
        channel: NewAppleUserChannel,
    ) -> Result<AppleUserChannelRecord, Error> {
        backend_apple_user_channel_upsert(&self.pool, channel).await
    }

    pub async fn device_by_certificate(
        &self,
        certificate_id: &str,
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

    pub async fn apple_device_authenticate(
        &self,
        input: AppleAuthenticateInput,
    ) -> Result<AppleAuthenticateOutcome, Error> {
        op("authenticate Apple device", async {
            let lock = self.pool.dialect().lock();
            let mut tx = begin_tx(&self.pool).await?;
            let tenant_sql = format!("SELECT 1 FROM tenants WHERE id = ?{lock}");
            mttx_sql::query(tenant_sql.as_str())
                .bind(&input.tenant_id)
                .fetch_optional::<(i64,)>(&mut tx)
                .await?;
            let certificate =
                load_apple_certificate(&mut tx, &input.tenant_id, &input.certificate_id)
                    .await?
                    .ok_or_else(|| Error::data("certificate does not exist"))?;
            let existing = load_device_by_udid(&mut tx, &input.tenant_id, &input.udid).await?;
            if let Some(bound) = &certificate.device_id
                && existing
                    .as_ref()
                    .is_none_or(|device| device.id.as_str() != bound)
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
                let counted = count_tenant_devices(&mut tx, &input.tenant_id).await?;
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
                        tenant_id: input.tenant_id.clone(),
                        id: DeviceId::new(input.new_device_id.clone()),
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
            .bind(&input.tenant_id)
            .bind(input.certificate_id)
            .execute(&mut tx)
            .await?;
            tx.commit().await?;
            Ok(AppleAuthenticateOutcome::Authenticated(Box::new(device)))
        })
        .await
    }

    pub async fn apple_device_token_update(
        &self,
        tenant: &TenantId,
        device_id: &DeviceId,
        input: AppleTokenUpdateInput,
    ) -> Result<Option<Device>, Error> {
        op("update Apple device token", async {
            let mut tx = begin_tx(&self.pool).await?;
            let Some(mut device) = load_device(&mut tx, tenant, device_id)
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
            tx.commit().await?;
            Ok(Some(device))
        })
        .await
    }

    /// Checks an Apple device out of management. Clears its push channel and
    /// revokes its certificates in the same transaction.
    pub async fn apple_device_checkout(
        &self,
        tenant: &TenantId,
        device_id: &DeviceId,
        now: Timestamp,
    ) -> Result<Option<Device>, Error> {
        op("checkout Apple device", async {
            let mut tx = begin_tx(&self.pool).await?;
            let Some(mut device) = load_device(&mut tx, tenant, device_id)
                .await?
                .filter(|device| device.apple().is_some())
            else {
                return Ok(None);
            };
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
            tx.commit().await?;
            Ok(Some(device))
        })
        .await
    }

    /// Apple devices with a due action or unenroll whose last push is older than cutoff.
    pub async fn apple_push_due(
        &self,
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
        device_id: &str,
    ) -> Result<Vec<AppleUserChannelRecord>, Error> {
        op("list Apple user channels", async {
            let sql = format!(
                "SELECT {columns} FROM apple_user_channels
         WHERE tenant_id = ? AND device_id = ? ORDER BY user_id ASC",
                columns = AppleUserChannelRecord::COLUMNS
            );
            let rows = mttx_sql::query(sql.as_str())
                .bind(tenant)
                .bind(device_id)
                .fetch_all::<AppleUserChannelRecord>(&self.pool)
                .await?;
            Ok(rows)
        })
        .await
    }

    pub async fn apple_user_channel_clear_push(
        &self,
        tenant: &TenantId,
        device_id: &str,
        user_id: &str,
    ) -> Result<bool, Error> {
        op("clear Apple user channel push", async {
            let result = mttx_sql::query(
                "UPDATE apple_user_channels SET topic = NULL, push_token = NULL, push_magic = NULL
         WHERE tenant_id = ? AND device_id = ? AND user_id = ?",
            )
            .bind(tenant)
            .bind(device_id)
            .bind(user_id)
            .execute(&self.pool)
            .await?;
            Ok(result.rows_affected() > 0)
        })
        .await
    }

    pub async fn apple_ca_current(
        &self,
        tenant: &TenantId,
    ) -> Result<Option<AppleCaRecord>, Error> {
        op("get current Apple CA", async {
            let sql = format!(
                "SELECT {columns} FROM apple_ca
         WHERE tenant_id = ? AND is_current = 1
         ORDER BY generation DESC LIMIT 1",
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

    pub async fn apple_ca_add(&self, ca: NewAppleCa) -> Result<AppleCaRecord, Error> {
        op("add Apple CA", async {
            let mut tx = begin_tx(&self.pool).await?;
            mttx_sql::query(
                "UPDATE apple_ca SET is_current = 0, retired_at = COALESCE(retired_at, ?)
         WHERE tenant_id = ? AND is_current = 1",
            )
            .bind(ca.created_at)
            .bind(&ca.tenant_id)
            .execute(&mut tx)
            .await?;
            mttx_sql::query(
                "INSERT INTO apple_ca
            (tenant_id, issuer_id, generation, cert_pem, key_storage_key, created_at,
             not_after, retired_at, is_current)
         VALUES (?, ?, ?, ?, ?, ?, ?, NULL, 1)",
            )
            .bind(&ca.tenant_id)
            .bind(&ca.issuer_id)
            .bind(ca.generation)
            .bind(&ca.cert_pem)
            .bind(&ca.key_storage_key)
            .bind(ca.created_at)
            .bind(ca.not_after)
            .execute(&mut tx)
            .await?;
            tx.commit().await?;
            Ok(AppleCaRecord {
                tenant_id: ca.tenant_id,
                issuer_id: ca.issuer_id,
                generation: ca.generation,
                cert_pem: ca.cert_pem,
                key_storage_key: ca.key_storage_key,
                created_at: ca.created_at,
                not_after: ca.not_after,
                retired_at: None,
                is_current: true,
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
            .bind(record.device_id.as_deref())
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
        id: &str,
    ) -> Result<Option<AppleIssuedCertificateRecord>, Error> {
        op("get Apple certificate", async {
            load_apple_certificate(&self.pool, tenant, id).await
        })
        .await
    }

    pub async fn apple_apns_request_create(
        &self,
        request: NewAppleApnsRequest,
    ) -> Result<AppleApnsRequestRecord, Error> {
        op("create Apple APNs request", async {
        let record = AppleApnsRequestRecord {
            id: request.id,
            tenant_id: request.tenant_id,
            apple_id: request.apple_id,
            encrypted_key: request.encrypted_key,
            csr_der: request.csr_der,
            state: "signed".to_owned(),
            plist: request.plist,
            certificate_pem: None,
            topic: None,
            fingerprint: None,
            not_before: None,
            not_after: None,
            created_by: request.created_by,
            imported_by: None,
            created_at: request.created_at,
            updated_at: request.created_at,
            completed_at: None,
        };
        mttx_sql::query(
        "INSERT INTO apple_apns_requests
            (id, tenant_id, apple_id, encrypted_key, csr_der, state, plist, created_by, created_at, updated_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&record.id)
    .bind(&record.tenant_id)
    .bind(record.apple_id.as_str())
    .bind(record.encrypted_key.as_str())
    .bind(record.csr_der.as_deref())
    .bind(record.state.as_str())
    .bind(record.plist.as_deref())
    .bind(Json(&record.created_by))
    .bind(record.created_at)
    .bind(record.updated_at)
    .execute(&self.pool)
    .await
    ?;
        Ok(record)
    }).await
    }

    pub async fn apple_apns_request_get(
        &self,
        tenant: &TenantId,
        id: &str,
    ) -> Result<Option<AppleApnsRequestRecord>, Error> {
        op("get Apple APNs request", async {
            load_apple_apns_request(&self.pool, tenant, id).await
        })
        .await
    }

    pub async fn apple_apns_request_list(
        &self,
        tenant: &TenantId,
    ) -> Result<Vec<AppleApnsRequestRecord>, Error> {
        op("list Apple APNs requests", async {
            let sql = format!(
                "SELECT {columns} FROM apple_apns_requests
         WHERE tenant_id = ? ORDER BY created_at DESC, id DESC",
                columns = AppleApnsRequestRow::COLUMNS
            );
            let rows = mttx_sql::query(sql.as_str())
                .bind(tenant)
                .fetch_all::<AppleApnsRequestRow>(&self.pool)
                .await?;
            Ok(rows.into_iter().map(AppleApnsRequestRecord::from).collect())
        })
        .await
    }

    /// Attach a validated certificate to a request and mark it imported.
    pub async fn apple_apns_request_complete(
        &self,
        tenant: &TenantId,
        id: &str,
        import: AppleApnsImport,
    ) -> Result<bool, Error> {
        op("complete Apple APNs request", async {
            let result = mttx_sql::query(
                "UPDATE apple_apns_requests SET
            state = 'imported', certificate_pem = ?, topic = ?, fingerprint = ?,
            not_before = ?, not_after = ?, imported_by = ?, completed_at = ?, updated_at = ?
         WHERE tenant_id = ? AND id = ?",
            )
            .bind(import.certificate_pem)
            .bind(import.topic)
            .bind(import.fingerprint)
            .bind(import.not_before)
            .bind(import.not_after)
            .bind(Json(&import.imported_by))
            .bind(import.imported_at)
            .bind(import.imported_at)
            .bind(tenant)
            .bind(id)
            .execute(&self.pool)
            .await?;
            Ok(result.rows_affected() > 0)
        })
        .await
    }
}

pub(super) async fn backend_apple_user_channel_upsert(
    pool: &Pool,
    channel: NewAppleUserChannel,
) -> Result<AppleUserChannelRecord, Error> {
    op("upsert Apple user channel", async {
        let sql = format!(
            "INSERT INTO apple_user_channels
            (tenant_id, device_id, user_id, user_short_name,
             user_long_name, topic, push_token, push_magic, configured, updated_at,
             created_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?){}",
            pool.dialect().upsert(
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
        let mut tx = pool.begin().await?;
        mttx_sql::query(sql.as_str())
            .bind(&channel.tenant_id)
            .bind(&channel.device_id)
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
        let record = load_apple_user_channel(
            &mut tx,
            &channel.tenant_id,
            &channel.device_id,
            &channel.user_id,
        )
        .await?
        .ok_or_else(|| Error::data("user channel disappeared"))?;
        tx.commit().await?;
        Ok(record)
    })
    .await
}
