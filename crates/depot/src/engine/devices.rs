use super::apple::apple_fields;
use super::*;
use crate::device::{
    Android, Apple, AppleFacts, Device, DeviceChange, DeviceState, EnrolledUser, Platform, Resume,
};
use crate::machines::device as machine;
use crate::machines::device_action::DeviceAction;
use crate::machines::step;
use crate::sql::sql_list;
use android_dm_declarations::{DeclarationState, DeclarationStatus};
use android_dm_policy::DeviceFacts;
use android_dm_protocol::{Command, CommandId, CommandOutcome};
use mttx_authz::{
    Device as DevicePrincipal, DeviceProtocol, DevicesManage, DevicesRead, Grant, Granted, On,
    Requirement, Tenant,
};
use mttx_domain::audit::{
    AuditData, CheckinMessage, CommandStatus, DeviceError, FactChange, Outcome, SettingFailure,
};
use mttx_domain::{CommandKind, DeviceActionKind};

/// The grant an Android device holds once it has authenticated: the device itself, in its tenant.
/// Protocol methods take it, so the device and tenant they act on come from the proof.
pub(crate) type DeviceGrant = Grant<DeviceProtocol, Tenant, DevicePrincipal>;

sql_row! {
    pub(super) struct DeviceRow {
        tenant_id: TenantId,
        id: DeviceId,
        platform: DevicePlatform,
        state: DeviceState,
        unenroll_resume: Option<Text<Resume>>,
        version: u64,
        manifest_token: Option<Sha256>,
        enrolled_user: Option<Json<EnrolledUser>>,
        enrolled_at: Timestamp,
        last_check_in_at: Option<Timestamp>,
        request_sequence: Option<u64>,
        handoff_id: Option<EnrollmentSessionId>,
        mode: Option<Text<ManagementMode>>,
        hardware_id: Option<String>,
        public_key_spki: Option<Vec<u8>>,
        certificate_id: Option<CertificateId>,
        facts: String,
        platform_state: String,
    }
}

impl TryFrom<DeviceRow> for Device {
    type Error = Error;

    fn try_from(row: DeviceRow) -> Result<Self, Error> {
        let unenroll_resume = row.unenroll_resume.map(|resume| resume.0);
        if (row.state == DeviceState::Unenrolling) != unenroll_resume.is_some() {
            return Err(Error::data("device resume does not match its state"));
        }
        let platform = match row.platform {
            DevicePlatform::Android => {
                let mode = row
                    .mode
                    .ok_or_else(|| Error::data("Android device has no management mode"))?
                    .0;
                let public_key_spki = row
                    .public_key_spki
                    .ok_or_else(|| Error::data("Android device has no public key"))?;
                let public_key_spki = String::from_utf8(public_key_spki)
                    .map_err(|_| Error::data("Android device public key is not UTF-8"))?;
                let stored = AndroidPlatformState::decode(&row.platform_state)?;
                Platform::Android(Android {
                    mode,
                    public_key_spki,
                    handoff_id: row
                        .handoff_id
                        .ok_or_else(|| Error::data("android device has no handoff"))?,
                    request_sequence: row.request_sequence.unwrap_or(0),
                    facts: serde_json::from_str(&row.facts)?,
                    last_status_token: stored.last_status_token,
                    statuses: stored.statuses,
                    last_error: stored.last_error,
                })
            }
            DevicePlatform::Apple => {
                let udid = row
                    .hardware_id
                    .ok_or_else(|| Error::data("Apple device has no UDID"))?;
                let stored = ApplePlatformState::decode(&row.platform_state)?;
                Platform::Apple(Apple {
                    udid,
                    certificate_id: row.certificate_id,
                    facts: serde_json::from_str::<AppleFacts>(&row.facts)?,
                    topic: stored.topic,
                    push_token: stored.push_token,
                    push_magic: stored.push_magic,
                    unlock_token: stored.unlock_token,
                    bootstrap_token: stored.bootstrap_token,
                    last_woken_at: stored.last_woken_at,
                })
            }
        };
        Ok(Device {
            tenant_id: row.tenant_id,
            id: row.id,
            state: row.state,
            unenroll_resume,
            version: row.version,
            manifest_token: row.manifest_token,
            enrolled_user: row.enrolled_user.map(|Json(user)| user),
            enrolled_at: row.enrolled_at,
            last_check_in_at: row.last_check_in_at,
            platform,
        })
    }
}

/// The platform columns of a device row, derived from the device.
struct PlatformColumns {
    platform: DevicePlatform,
    request_sequence: Option<u64>,
    handoff_id: Option<EnrollmentSessionId>,
    mode: Option<Text<ManagementMode>>,
    hardware_id: Option<String>,
    public_key_spki: Option<Vec<u8>>,
    certificate_id: Option<CertificateId>,
    facts: String,
    platform_state: String,
}

fn platform_columns(device: &Device) -> Result<PlatformColumns, Error> {
    Ok(match &device.platform {
        Platform::Android(android) => PlatformColumns {
            platform: DevicePlatform::Android,
            request_sequence: Some(android.request_sequence),
            handoff_id: Some(android.handoff_id.clone()),
            mode: Some(Text(android.mode)),
            hardware_id: None,
            public_key_spki: Some(android.public_key_spki.clone().into_bytes()),
            certificate_id: None,
            facts: serde_json::to_string(&android.facts)?,
            platform_state: AndroidPlatformState {
                last_status_token: android.last_status_token.clone(),
                statuses: android.statuses.clone(),
                last_error: android.last_error.clone(),
            }
            .encode()?,
        },
        Platform::Apple(apple) => PlatformColumns {
            platform: DevicePlatform::Apple,
            request_sequence: None,
            handoff_id: None,
            mode: None,
            hardware_id: Some(apple.udid.clone()),
            public_key_spki: None,
            certificate_id: apple.certificate_id.clone(),
            facts: serde_json::to_string(&apple.facts)?,
            platform_state: ApplePlatformState {
                topic: apple.topic.clone(),
                push_token: apple.push_token.clone(),
                push_magic: apple.push_magic.clone(),
                unlock_token: apple.unlock_token.clone(),
                bootstrap_token: apple.bootstrap_token.clone(),
                last_woken_at: apple.last_woken_at,
            }
            .encode()?,
        },
    })
}

/// Inserts a new device. Its identity columns (platform, UDID, public key, mode,
/// handoff and request sequence) are set here and never written again.
pub(super) async fn insert_device<E>(executor: E, device: &Device) -> Result<(), Error>
where
    E: mttx_sql::Executor,
{
    let columns = platform_columns(device)?;
    mttx_sql::query(
        "INSERT INTO devices
            (tenant_id, id, platform, state, unenroll_resume, version, request_sequence,
             manifest_token, handoff_id, mode, hardware_id, public_key_spki, certificate_id,
             enrolled_user, enrolled_at, last_check_in_at, facts, platform_state)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&device.tenant_id)
    .bind(Text(device.id.clone()))
    .bind(columns.platform)
    .bind(device.state)
    .bind(device.unenroll_resume.map(Text))
    .bind(device.version)
    .bind(columns.request_sequence)
    .bind(device.manifest_token.clone())
    .bind(columns.handoff_id)
    .bind(columns.mode)
    .bind(columns.hardware_id)
    .bind(columns.public_key_spki)
    .bind(columns.certificate_id)
    .bind(device.enrolled_user.clone().map(Json))
    .bind(device.enrolled_at)
    .bind(device.last_check_in_at)
    .bind(columns.facts)
    .bind(columns.platform_state)
    .execute(executor)
    .await?;
    Ok(())
}

/// Writes a device's mutable state if it is still at the version it was read at,
/// then advances its version.
pub(super) async fn write_device<E>(executor: E, device: &mut Device) -> Result<(), Error>
where
    E: mttx_sql::Executor,
{
    let columns = platform_columns(device)?;
    let expected_version = device.version;
    let changed = mttx_sql::query(
        "UPDATE devices SET
            state = ?, unenroll_resume = ?, version = version + 1, manifest_token = ?,
            certificate_id = ?, enrolled_user = ?, enrolled_at = ?, last_check_in_at = ?,
            facts = ?, platform_state = ?
         WHERE tenant_id = ? AND id = ? AND version = ?",
    )
    .bind(device.state)
    .bind(device.unenroll_resume.map(Text))
    .bind(device.manifest_token.clone())
    .bind(columns.certificate_id)
    .bind(device.enrolled_user.clone().map(Json))
    .bind(device.enrolled_at)
    .bind(device.last_check_in_at)
    .bind(columns.facts)
    .bind(columns.platform_state)
    .bind(&device.tenant_id)
    .bind(Text(device.id.clone()))
    .bind(expected_version)
    .execute(executor)
    .await?
    .rows_affected();
    if changed == 0 {
        return Err(Error::data("device changed concurrently"));
    }
    device.version = expected_version + 1;
    Ok(())
}

pub(super) async fn count_tenant_devices<E>(executor: E, tenant: &TenantId) -> Result<u32, Error>
where
    E: mttx_sql::Executor,
{
    Ok(mttx_sql::query(
        "SELECT COUNT(*) FROM devices
         WHERE tenant_id = ?
           AND ((platform = 'android' AND state IN ('enrolled', 'unenrolling'))
             OR (platform = 'apple' AND state IN ('enrolling', 'enrolled')))",
    )
    .bind(tenant)
    .fetch_one::<(u32,)>(executor)
    .await?
    .0)
}

pub(super) fn classify_existing_device(
    device: Device,
    handoff_id: &EnrollmentSessionId,
) -> DeviceEnrollOutcome {
    let same_handoff = device
        .android()
        .is_some_and(|android| &android.handoff_id == handoff_id);
    if device.state == DeviceState::Enrolled && same_handoff {
        DeviceEnrollOutcome::Existing(device)
    } else {
        DeviceEnrollOutcome::Retired(device)
    }
}

pub(super) async fn load_device<E>(
    executor: E,
    tenant: &TenantId,
    id: &DeviceId,
) -> Result<Option<Device>, Error>
where
    E: mttx_sql::Executor,
{
    mttx_sql::query(format!(
        "SELECT {} FROM devices WHERE tenant_id = ? AND id = ?",
        DeviceRow::COLUMNS
    ))
    .bind(tenant)
    .bind(Text(id.clone()))
    .fetch_optional::<DeviceRow>(executor)
    .await?
    .map(Device::try_from)
    .transpose()
}

pub(super) async fn load_device_by_key<E>(
    executor: E,
    tenant: &TenantId,
    public_key_spki: &str,
) -> Result<Option<Device>, Error>
where
    E: mttx_sql::Executor,
{
    mttx_sql::query(format!(
        "SELECT {} FROM devices WHERE tenant_id = ? AND platform = 'android' AND public_key_spki = ?",
        DeviceRow::COLUMNS
    ))
    .bind(tenant)
    .bind(public_key_spki.as_bytes())
    .fetch_optional::<DeviceRow>(executor)
    .await?
    .map(Device::try_from)
    .transpose()
}

pub(super) async fn load_device_by_udid<E>(
    executor: E,
    tenant: &TenantId,
    udid: &str,
) -> Result<Option<Device>, Error>
where
    E: mttx_sql::Executor,
{
    mttx_sql::query(format!(
        "SELECT {} FROM devices WHERE tenant_id = ? AND hardware_id = ? AND platform = 'apple'",
        DeviceRow::COLUMNS
    ))
    .bind(tenant)
    .bind(udid)
    .fetch_optional::<DeviceRow>(executor)
    .await?
    .map(Device::try_from)
    .transpose()
}

/// Applies a data-only change. Changes never move the lifecycle state.
pub(super) fn apply_change(
    device: &mut Device,
    change: DeviceChange,
    now: Timestamp,
) -> Result<(), Error> {
    match change {
        DeviceChange::AppleFacts(facts) => {
            apple_fields(device)?.facts = facts;
            device.last_check_in_at = Some(now);
        }
        DeviceChange::Manifest(token) => {
            device.manifest_token = Some(token);
            device.last_check_in_at = Some(now);
        }
        DeviceChange::BootstrapToken(token) => {
            apple_fields(device)?.bootstrap_token = token;
            device.last_check_in_at = Some(now);
        }
        DeviceChange::ClearPush => {
            let apple = apple_fields(device)?;
            apple.topic = None;
            apple.push_token = None;
            apple.push_magic = None;
        }
        DeviceChange::Woken => apple_fields(device)?.last_woken_at = Some(now),
    }
    Ok(())
}

/// The Android command that carries an action, or `None` for an action Android devices are not sent.
fn android_command(kind: DeviceActionKind, id: CommandId) -> Option<Command> {
    Some(match kind {
        DeviceActionKind::Sync => Command::Sync { id },
        DeviceActionKind::Restart => Command::Restart { id },
        DeviceActionKind::Lock => Command::Lock { id },
        DeviceActionKind::Wipe => Command::Wipe { id },
        DeviceActionKind::Unenroll => Command::Unenroll { id },
        DeviceActionKind::Shutdown
        | DeviceActionKind::ClearPasscode
        | DeviceActionKind::EnableLostMode
        | DeviceActionKind::DisableLostMode
        | DeviceActionKind::PlayLostModeSound => return None,
    })
}

/// Applies the lifecycle move an action at `point` causes to `device`, returning
/// whether the device changed. The caller writes the device in the same transaction.
/// A failed or cancelled action reverts only when no other unenroll or wipe is still
/// in progress, so it must run after the action's own state is written.
pub(super) async fn apply_action_point<E>(
    executor: E,
    device: &mut Device,
    action: CommandKind,
    point: machine::ActionPoint,
    now: Timestamp,
) -> Result<bool, Error>
where
    E: mttx_sql::Executor,
{
    let Some(event) = action
        .action()
        .and_then(|kind| machine::device_event_for(&device.platform, kind, point))
    else {
        return Ok(false);
    };
    if matches!(
        point,
        machine::ActionPoint::Failed | machine::ActionPoint::Cancelled
    ) {
        let in_progress = mttx_sql::query(format!(
            "SELECT COUNT(*) FROM device_actions
             WHERE tenant_id = ? AND device_id = ? AND action_type IN ({lifecycle})
               AND state NOT IN ({terminal})",
            lifecycle = sql_list(DeviceActionKind::LIFECYCLE, DeviceActionKind::as_str),
            terminal = sql_list(CommandState::TERMINAL, CommandState::as_str),
        ))
        .bind(&device.tenant_id)
        .bind(Text(device.id.clone()))
        .fetch_one::<(u32,)>(executor)
        .await?
        .0;
        if in_progress > 0 {
            return Ok(false);
        }
    }
    Ok(machine::step(device, event, now).is_ok())
}

/// Whether one change took a device out of management: it was managed and now is unenrolled.
pub(super) fn leaves_management(before: DeviceState, after: DeviceState) -> bool {
    before != DeviceState::Unenrolled && after == DeviceState::Unenrolled
}

/// Applies the lifecycle move of an action at `point` to its device, in the caller's transaction.
pub(super) async fn move_for_action(
    tx: &mut Transaction,
    tenant: &TenantId,
    device_id: &DeviceId,
    action_type: CommandKind,
    point: machine::ActionPoint,
    now: Timestamp,
) -> Result<(), Error> {
    let Some(mut device) = load_device(&mut *tx, tenant, device_id).await? else {
        return Ok(());
    };
    if apply_action_point(&mut *tx, &mut device, action_type, point, now).await? {
        write_device(&mut *tx, &mut device).await?;
    }
    Ok(())
}

/// The report a device gave for one command: its status, the outcome the event records, and
/// the errors it reported.
fn command_report(
    outcome: CommandOutcome,
    detail: Option<&str>,
) -> (CommandStatus, Outcome, Vec<DeviceError>) {
    let errors: Vec<DeviceError> = detail
        .map(|message| DeviceError {
            domain: None,
            code: None,
            message: message.to_owned(),
        })
        .into_iter()
        .collect();
    let failure = |code: &str| Outcome::Failure {
        code: code.to_owned(),
        message: detail.unwrap_or(code).to_owned(),
    };
    match outcome {
        CommandOutcome::Received => (
            CommandStatus::Other("received".to_owned()),
            Outcome::Success,
            errors,
        ),
        CommandOutcome::Completed => (CommandStatus::Acknowledged, Outcome::Success, errors),
        CommandOutcome::Failed => (CommandStatus::Error, failure("failed"), errors),
        CommandOutcome::Unsupported => (
            CommandStatus::Other("unsupported".to_owned()),
            failure("unsupported"),
            errors,
        ),
    }
}

/// The applied count and the failed settings of a device's status report. A declaration
/// that is failed or unsupported is a failure, carrying the device's code or reason.
fn declaration_report(statuses: &[DeclarationStatus]) -> (u32, Vec<SettingFailure>) {
    let applied = statuses
        .iter()
        .filter(|status| matches!(status.state, DeclarationState::Applied))
        .count();
    let failures = statuses
        .iter()
        .filter_map(|status| {
            let setting = status.id.to_string();
            match &status.state {
                DeclarationState::Failed { code } => Some(SettingFailure {
                    setting,
                    code: Some(code.clone()),
                    message: code.clone(),
                }),
                DeclarationState::Unsupported { reason } => Some(SettingFailure {
                    setting,
                    code: None,
                    message: reason.clone(),
                }),
                _ => None,
            }
        })
        .collect();
    (u32::try_from(applied).unwrap_or(u32::MAX), failures)
}

/// The facts whose value differs between two syncs, with their values before and after.
fn fact_changes(before: &DeviceFacts, after: &DeviceFacts) -> Vec<FactChange> {
    [
        (
            "os_version",
            before.os_version.clone(),
            after.os_version.clone(),
        ),
        (
            "sdk_int",
            before.sdk_int.map(|level| level.to_string()),
            after.sdk_int.map(|level| level.to_string()),
        ),
        (
            "management_mode",
            before.management_mode.map(|mode| mode.as_str().to_owned()),
            after.management_mode.map(|mode| mode.as_str().to_owned()),
        ),
        (
            "capabilities",
            capabilities_text(&before.capabilities),
            capabilities_text(&after.capabilities),
        ),
    ]
    .into_iter()
    .filter(|(_, before, after)| before != after)
    .map(|(name, before, after)| FactChange {
        name: name.to_owned(),
        before,
        after,
    })
    .collect()
}

fn capabilities_text(capabilities: &BTreeSet<String>) -> Option<String> {
    (!capabilities.is_empty()).then(|| capabilities.iter().cloned().collect::<Vec<_>>().join(","))
}

/// The user a device is enrolled for, as the audit trail names them: their email when they
/// have one, otherwise their subject.
fn enrolled_user_label(user: &EnrolledUser) -> String {
    user.email.clone().unwrap_or_else(|| user.subject.clone())
}

impl Depot {
    /// Devices that count against the tenant's limits: Android devices that are
    /// enrolled or unenrolling, and Apple devices that are enrolling or enrolled.
    pub async fn tenant_enrolled_device_count(&self, id: &TenantId) -> Result<u32, Error> {
        op("count enrolled tenant devices", async {
            count_tenant_devices(&self.pool, id).await
        })
        .await
    }

    /// A device on either platform.
    pub async fn device_get(
        &self,
        tenant: &TenantId,
        id: &DeviceId,
    ) -> Result<Option<Device>, Error> {
        op("get device", async {
            load_device(&self.pool, tenant, id).await
        })
        .await
    }

    /// The device with `id` in the grant's tenant, bound to the grant. `None` when the
    /// tenant has no such device.
    pub async fn device_bind<R: Requirement>(
        &self,
        grant: &Grant<R>,
        id: &DeviceId,
    ) -> Result<Option<Grant<R, On<Device, Tenant>>>, Error> {
        op("bind device", async {
            let Some(device) = load_device(&self.pool, grant.tenant(), id).await? else {
                return Ok(None);
            };
            grant
                .clone()
                .bind(device)
                .map(Some)
                .map_err(|_| Error::data("device is outside the grant's tenant"))
        })
        .await
    }

    /// The Android device that holds this public key in the tenant, if any.
    pub async fn device_by_key(
        &self,
        tenant: &TenantId,
        public_key_spki: &str,
    ) -> Result<Option<Device>, Error> {
        op("get device by key", async {
            load_device_by_key(&self.pool, tenant, public_key_spki).await
        })
        .await
    }

    /// Creates the device for a confirmed enrollment. The grant's principal is the new device and
    /// its tenant is where the device enrolls. Reads the tenant's device count under the tenant's
    /// row lock, so `max_devices` is never exceeded. Records `device.enrolled` in the device's
    /// transaction; a retry or a refusal records nothing.
    pub async fn device_enroll(
        &self,
        grant: &DeviceGrant,
        enrollment: NewDeviceEnrollment,
    ) -> Result<DeviceEnrollOutcome, Error> {
        op("enroll device", async {
            let tenant = grant.tenant();
            let mut tx = begin_tx(&self.pool).await?;
            let tenant_sql = format!(
                "SELECT 1 FROM tenants WHERE id = ?{}",
                self.pool.dialect().lock()
            );
            mttx_sql::query(tenant_sql.as_str())
                .bind(tenant)
                .fetch_optional::<(i64,)>(&mut tx)
                .await?;
            if let Some(existing) =
                load_device_by_key(&mut tx, tenant, &enrollment.device_public_key_spki).await?
            {
                return Ok(classify_existing_device(existing, &enrollment.handoff_id));
            }
            if enrollment.max_devices.is_some() {
                let counted = count_tenant_devices(&mut tx, tenant).await?;
                if !crate::admit(false, counted, enrollment.max_devices) {
                    return Ok(DeviceEnrollOutcome::LimitReached);
                }
            }
            let (state, unenroll_resume) =
                machine::start(machine::Event::EnrollAndroid, enrollment.now)
                    .map_err(|_| Error::data("Android enrollment was refused"))?;
            let user = enrollment.enrolled_user.as_ref().map(enrolled_user_label);
            let device = Device {
                tenant_id: tenant.clone(),
                id: grant.principal().device.clone(),
                state,
                unenroll_resume,
                version: 0,
                manifest_token: None,
                enrolled_user: enrollment.enrolled_user,
                enrolled_at: enrollment.now,
                last_check_in_at: None,
                platform: Platform::Android(Android {
                    mode: enrollment.mode,
                    public_key_spki: enrollment.device_public_key_spki,
                    handoff_id: enrollment.handoff_id,
                    request_sequence: 0,
                    facts: DeviceFacts::default(),
                    last_status_token: None,
                    statuses: Vec::new(),
                    last_error: None,
                }),
            };
            insert_device(&mut tx, &device).await?;
            self.record(
                &mut tx,
                grant,
                Outcome::Success,
                AuditData::DeviceEnrolled {
                    device: device.id.clone(),
                    platform: DevicePlatform::Android,
                    user,
                },
            )
            .await?;
            tx.commit().await?;
            Ok(DeviceEnrollOutcome::Enrolled(device))
        })
        .await
    }

    /// One admin page of devices across both platforms, in the grant's tenant.
    pub async fn device_list(
        &self,
        grant: &Grant<DevicesRead>,
        filter: DeviceListFilter,
    ) -> Result<DeviceListPage, Error> {
        self.device_list_all(grant.tenant(), filter).await
    }

    /// One page across both platforms from the merged devices table. Used by the
    /// device protocol and the push loop, which hold no grant.
    pub async fn device_list_all(
        &self,
        tenant: &TenantId,
        filter: DeviceListFilter,
    ) -> Result<DeviceListPage, Error> {
        op("list devices", async {
            let limit = page_limit(filter.limit);
            let query = mttx_sql::query(format!(
                "SELECT {} FROM devices WHERE tenant_id = ?",
                DeviceRow::COLUMNS
            ))
            .bind(tenant)
            .filter(" AND platform = ?", filter.platform)
            .filter(" AND mode = ?", filter.mode.map(Text))
            .filter(" AND state = ?", filter.state)
            .filter_n(
                " AND (INSTR(LOWER(id), LOWER(?)) > 0
                OR INSTR(LOWER(COALESCE(hardware_id, '')), LOWER(?)) > 0
                OR INSTR(LOWER(facts), LOWER(?)) > 0)",
                filter.search.as_ref(),
                3,
            )
            .filter(" AND id > ?", filter.cursor.map(Text));
            let rows = query
                .push(" ORDER BY id ASC LIMIT ?")
                .bind(limit as i64 + 1)
                .fetch_all::<DeviceRow>(&self.pool)
                .await?;
            let devices = rows
                .into_iter()
                .map(Device::try_from)
                .collect::<Result<Vec<_>, Error>>()?;
            let (items, next_cursor) = split_page(devices, limit, |device| device.id.clone());
            Ok(DeviceListPage { items, next_cursor })
        })
        .await
    }

    /// Applies one Android sync for the grant's device: the command acknowledgements it carries,
    /// its status report and facts, and the commands now due. Records in the same transaction:
    /// `device.command_result` for each acknowledgement that moved a command,
    /// `device.command_delivered` for each command that moved to delivered, `device.sync` when
    /// the sync carried a status report or changed facts, and `device.checkin`.
    pub async fn device_sync(
        &self,
        grant: &DeviceGrant,
        update: DeviceSyncUpdate,
    ) -> Result<Option<DeviceSyncOutcome>, Error> {
        op("sync Android device", async {
            let tenant = grant.tenant();
            let device_id = grant.principal().device.clone();
            let mut tx = begin_tx(&self.pool).await?;
            let Some(mut device) = load_device(&mut tx, tenant, &device_id)
                .await?
                .filter(|device| device.android().is_some())
            else {
                return Ok(None);
            };
            let state_before = device.state;
            for ack in &update.command_acks {
                let Some(record) = load_device_action(&mut tx, tenant, &device_id, &ack.id).await?
                else {
                    continue;
                };
                let event = crate::machines::device_action::Event::Acknowledged {
                    outcome: ack.outcome,
                    detail: ack.detail.clone(),
                    at: update.now,
                };
                let Some(mut next) = step::<DeviceAction, _>(&record, event, update.now)? else {
                    continue;
                };
                write_device_action_state(&mut tx, &mut next).await?;
                let (status, outcome, errors) = command_report(ack.outcome, ack.detail.as_deref());
                self.record(
                    &mut tx,
                    grant,
                    outcome,
                    AuditData::DeviceCommandResult {
                        device: device_id.clone(),
                        command: ack.id.clone(),
                        request_type: Some(record.action_type.as_str().to_owned()),
                        status,
                        errors,
                    },
                )
                .await?;
                let point = match ack.outcome {
                    CommandOutcome::Received => machine::ActionPoint::Received,
                    CommandOutcome::Completed => machine::ActionPoint::Completed,
                    CommandOutcome::Failed | CommandOutcome::Unsupported => {
                        machine::ActionPoint::Failed
                    }
                };
                apply_action_point(&mut tx, &mut device, record.action_type, point, update.now)
                    .await?;
            }

            let facts_before = device
                .android()
                .map(|android| android.facts.clone())
                .unwrap_or_default();
            apply_sync_metadata(&mut device, &update)?;
            let facts = fact_changes(&facts_before, &update.facts);
            let (applied, failures) = update
                .statuses
                .as_deref()
                .map(declaration_report)
                .unwrap_or_default();

            let command_records: Vec<DeviceActionRecord> = mttx_sql::query(format!(
                "SELECT {} FROM device_actions
         WHERE tenant_id = ? AND device_id = ?
           AND action_type IN ({android})
           AND state IN ('queued', 'delivered')
           AND cancelled_at IS NULL AND completed_at IS NULL AND failed_at IS NULL
           AND acknowledged_at IS NULL
         ORDER BY requested_at, id",
                DeviceActionRow::COLUMNS,
                android = sql_list(DeviceActionKind::ANDROID, DeviceActionKind::as_str),
            ))
            .bind(tenant)
            .bind(Text(device_id.clone()))
            .fetch_all::<DeviceActionRow>(&mut tx)
            .await?
            .into_iter()
            .map(DeviceActionRecord::from)
            .collect();
            let mut commands = Vec::with_capacity(command_records.len());
            for record in &command_records {
                let Some(command) = record
                    .action_type
                    .action()
                    .and_then(|kind| android_command(kind, record.id.clone()))
                else {
                    continue;
                };
                if record.state == CommandState::Queued {
                    let event = crate::machines::device_action::Event::Delivered { at: update.now };
                    if let Some(mut next) = step::<DeviceAction, _>(record, event, update.now)? {
                        write_device_action_state(&mut tx, &mut next).await?;
                        self.record(
                            &mut tx,
                            grant,
                            Outcome::Success,
                            AuditData::DeviceCommandDelivered {
                                device: device_id.clone(),
                                command: record.id.clone(),
                                request_type: record.action_type.as_str().to_owned(),
                            },
                        )
                        .await?;
                    }
                }
                commands.push(command);
            }

            let stored_status_token = device
                .android()
                .and_then(|android| android.last_status_token.clone());
            write_device(&mut tx, &mut device).await?;
            self.record(
                &mut tx,
                grant,
                Outcome::Success,
                AuditData::DeviceCheckin {
                    device: device_id.clone(),
                    platform: DevicePlatform::Android,
                    message: CheckinMessage::AndroidSync,
                },
            )
            .await?;
            if update.statuses.is_some() || !facts.is_empty() {
                let outcome = if failures.is_empty() {
                    Outcome::Success
                } else {
                    Outcome::Failure {
                        code: "settings_failed".to_owned(),
                        message: format!("{} setting(s) failed to apply", failures.len()),
                    }
                };
                self.record(
                    &mut tx,
                    grant,
                    outcome,
                    AuditData::DeviceSync {
                        device: device_id,
                        platform: DevicePlatform::Android,
                        applied,
                        failures,
                        facts,
                    },
                )
                .await?;
            }
            if leaves_management(state_before, device.state) {
                self.record(
                    &mut tx,
                    grant,
                    Outcome::Success,
                    AuditData::DeviceUnenrolled {
                        device: grant.principal().device.clone(),
                        platform: DevicePlatform::Android,
                        reason: None,
                    },
                )
                .await?;
            }
            tx.commit().await?;
            Ok(Some(DeviceSyncOutcome {
                device,
                commands,
                stored_status_token,
            }))
        })
        .await
    }

    /// Remove a device that is no longer managed and its dependent rows. The
    /// `device.deleted` event commits with the delete; a delete that removes nothing
    /// records none.
    pub async fn device_delete(
        &self,
        grant: &Grant<DevicesManage, On<Device, Tenant>>,
    ) -> Result<DeviceDeleteOutcome, Error> {
        op("delete device", async {
            let tenant = grant.tenant();
            let device_id = &grant.scope().resource().id;
            let mut tx = begin_tx(&self.pool).await?;
            let row: Option<(DevicePlatform, DeviceState)> = mttx_sql::query(
                "SELECT platform, state FROM devices WHERE tenant_id = ? AND id = ?",
            )
            .bind(tenant)
            .bind(Text(device_id.clone()))
            .fetch_optional(&mut tx)
            .await?;
            let Some((platform, state)) = row else {
                return Ok(DeviceDeleteOutcome::NotFound);
            };
            if mttx_domain::still_managed(platform, state) {
                return Ok(DeviceDeleteOutcome::StillManaged);
            }
            mttx_sql::query("DELETE FROM device_actions WHERE tenant_id = ? AND device_id = ?")
                .bind(tenant)
                .bind(Text(device_id.clone()))
                .execute(&mut tx)
                .await?;
            mttx_sql::query(
                "DELETE FROM apple_user_channels WHERE tenant_id = ? AND device_id = ?",
            )
            .bind(tenant)
            .bind(Text(device_id.clone()))
            .execute(&mut tx)
            .await?;
            mttx_sql::query(
                "DELETE FROM apple_issued_certificates WHERE tenant_id = ? AND device_id = ?",
            )
            .bind(tenant)
            .bind(Text(device_id.clone()))
            .execute(&mut tx)
            .await?;
            let result = mttx_sql::query("DELETE FROM devices WHERE tenant_id = ? AND id = ?")
                .bind(tenant)
                .bind(Text(device_id.clone()))
                .execute(&mut tx)
                .await?;
            if result.rows_affected() == 0 {
                return Ok(DeviceDeleteOutcome::NotFound);
            }
            self.record(
                &mut tx,
                grant,
                Outcome::Success,
                AuditData::DeviceDeleted {
                    device: device_id.clone(),
                },
            )
            .await?;
            tx.commit().await?;
            Ok(DeviceDeleteOutcome::Deleted)
        })
        .await
    }

    /// Records that the grant's Android device has left management, completing its pending
    /// unenroll and wipe actions. Records `device.checkin` with `checkin` in the same
    /// transaction, and `device.unenrolled` with `reason` when the device changes state.
    pub async fn device_unenrolled(
        &self,
        grant: &DeviceGrant,
        checkin: CheckinMessage,
        reason: Option<String>,
        now: Timestamp,
    ) -> Result<Option<Device>, Error> {
        op("record device unenrolled", async {
            let tenant = grant.tenant();
            let device_id = grant.principal().device.clone();
            let mut tx = begin_tx(&self.pool).await?;
            let Some(mut device) = load_device(&mut tx, tenant, &device_id)
                .await?
                .filter(|device| device.android().is_some())
            else {
                return Ok(None);
            };
            self.record(
                &mut tx,
                grant,
                Outcome::Success,
                AuditData::DeviceCheckin {
                    device: device_id.clone(),
                    platform: DevicePlatform::Android,
                    message: checkin,
                },
            )
            .await?;
            let before = device.state;
            if machine::step(&mut device, machine::Event::UnenrollCompleted, now).is_err() {
                tx.commit().await?;
                return Ok(Some(device));
            }
            let actions: Vec<DeviceActionRecord> = mttx_sql::query(format!(
                "SELECT {} FROM device_actions
         WHERE tenant_id = ? AND device_id = ?
           AND action_type IN ({lifecycle})
           AND state NOT IN ({terminal})",
                DeviceActionRow::COLUMNS,
                lifecycle = sql_list(DeviceActionKind::LIFECYCLE, DeviceActionKind::as_str),
                terminal = sql_list(CommandState::TERMINAL, CommandState::as_str),
            ))
            .bind(tenant)
            .bind(Text(device_id.clone()))
            .fetch_all::<DeviceActionRow>(&mut tx)
            .await?
            .into_iter()
            .map(DeviceActionRecord::from)
            .collect();
            for action in &actions {
                let event = crate::machines::device_action::Event::CheckedIn { at: now };
                if let Some(mut next) = step::<DeviceAction, _>(action, event, now)? {
                    write_device_action_state(&mut tx, &mut next).await?;
                }
            }
            write_device(&mut tx, &mut device).await?;
            if device.state != before {
                self.record(
                    &mut tx,
                    grant,
                    Outcome::Success,
                    AuditData::DeviceUnenrolled {
                        device: device_id,
                        platform: DevicePlatform::Android,
                        reason,
                    },
                )
                .await?;
            }
            tx.commit().await?;
            Ok(Some(device))
        })
        .await
    }

    /// Moves a device through a lifecycle event. Returns the device after the move,
    /// or `None` when the device is missing or the event is refused in its state.
    pub async fn device_lifecycle(
        &self,
        tenant: &TenantId,
        id: &DeviceId,
        event: machine::Event,
        now: Timestamp,
    ) -> Result<Option<Device>, Error> {
        op("move device lifecycle", async {
            let mut tx = begin_tx(&self.pool).await?;
            let Some(mut device) = load_device(&mut tx, tenant, id).await? else {
                return Ok(None);
            };
            if machine::step(&mut device, event, now).is_err() {
                return Ok(None);
            }
            write_device(&mut tx, &mut device).await?;
            tx.commit().await?;
            Ok(Some(device))
        })
        .await
    }

    /// Applies a data-only change to a device. Returns the device after the change,
    /// or `None` when the device does not exist.
    pub async fn device_change(
        &self,
        tenant: &TenantId,
        id: &DeviceId,
        change: DeviceChange,
        now: Timestamp,
    ) -> Result<Option<Device>, Error> {
        op("change device", async {
            let mut tx = begin_tx(&self.pool).await?;
            let Some(mut device) = load_device(&mut tx, tenant, id).await? else {
                return Ok(None);
            };
            apply_change(&mut device, change, now)?;
            write_device(&mut tx, &mut device).await?;
            tx.commit().await?;
            Ok(Some(device))
        })
        .await
    }

    /// Atomically advance an Android device's last accepted request sequence.
    ///
    /// Returns `true` when `sequence` is greater than the stored sequence.
    pub async fn device_advance_request_sequence(
        &self,
        tenant: &TenantId,
        id: &DeviceId,
        sequence: u64,
    ) -> Result<bool, Error> {
        op("advance device request sequence", async {
            let result = mttx_sql::query(
                "UPDATE devices SET request_sequence = ?
         WHERE tenant_id = ? AND id = ? AND platform = 'android' AND request_sequence < ?",
            )
            .bind(sequence)
            .bind(tenant)
            .bind(Text(id.clone()))
            .bind(sequence)
            .execute(&self.pool)
            .await?;
            Ok(result.rows_affected() > 0)
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_action_has_an_android_command_exactly_when_android_is_sent_it() {
        for kind in DeviceActionKind::ALL {
            assert_eq!(
                android_command(kind, CommandId::from_label("cmd")).is_some(),
                DeviceActionKind::ANDROID.contains(&kind),
                "{kind:?}"
            );
        }
    }
}
