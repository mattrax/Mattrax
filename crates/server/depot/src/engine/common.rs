use super::*;
use crate::device::{
    Android, Apple, AppleFacts, Device, DeviceState, EnrolledUser, Platform, Resume,
};

pub(super) async fn begin_tx(pool: &Pool) -> Result<Transaction, Error> {
    Ok(pool.begin().await?)
}

pub(super) fn page_limit(requested: u32) -> usize {
    requested.clamp(1, 100) as usize
}

/// Splits a fetched page of `limit + 1` rows. The cursor is taken from the last row kept.
pub(super) fn split_page<T, C>(
    mut rows: Vec<T>,
    limit: usize,
    cursor: impl Fn(&T) -> C,
) -> (Vec<T>, Option<C>) {
    if rows.len() <= limit {
        return (rows, None);
    }
    rows.truncate(limit);
    let next = rows.last().map(cursor);
    (rows, next)
}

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
