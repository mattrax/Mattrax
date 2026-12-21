//! Pure state transitions for the Android device and command lifecycle.
//!
//! Keeping the rules here means the SQLite and MySQL depots share one
//! executable specification. The backends only persist the result of a
//! transition; they do not decide whether a transition is legal.

use android_dm_protocol::CommandOutcome;

use crate::android::{
    DeviceRecord, DeviceSyncUpdate, EnrollmentCompleteOutcome, EnrollmentCompletion,
    EnrollmentSessionRecord,
};

/// The lifecycle state of a device command row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommandState {
    Queued,
    Delivered,
    Acknowledged,
    Completed,
    Failed,
    Cancelled,
}

impl CommandState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Delivered => "delivered",
            Self::Acknowledged => "acknowledged",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "queued" => Some(Self::Queued),
            "delivered" => Some(Self::Delivered),
            "acknowledged" => Some(Self::Acknowledged),
            "completed" => Some(Self::Completed),
            "failed" => Some(Self::Failed),
            "cancelled" => Some(Self::Cancelled),
            _ => None,
        }
    }

    /// Terminal states cannot be changed by a late device acknowledgement.
    pub fn is_terminal(self) -> bool {
        matches!(self, Self::Completed | Self::Failed | Self::Cancelled)
    }

    /// A queued command is the only state the server still delivers.
    pub fn is_queued(self) -> bool {
        self == Self::Queued
    }

    /// Whether a command is still outstanding for queueing duplicate checks.
    pub fn is_active(self) -> bool {
        matches!(self, Self::Queued | Self::Delivered)
    }

    /// The next state after the device fetched the command.
    pub fn delivered(self) -> Option<Self> {
        (self == Self::Queued).then_some(Self::Delivered)
    }

    /// The next state after a device acknowledgement, or `None` when the
    /// acknowledgement is stale or idempotent and must not write the row.
    pub fn acknowledged(self, outcome: CommandOutcome) -> Option<Self> {
        if self.is_terminal() {
            return None;
        }
        match outcome {
            CommandOutcome::Received => match self {
                Self::Queued | Self::Delivered => Some(Self::Acknowledged),
                Self::Acknowledged | Self::Completed | Self::Failed | Self::Cancelled => None,
            },
            CommandOutcome::Completed => match self {
                Self::Completed => None,
                _ => Some(Self::Completed),
            },
            CommandOutcome::Failed | CommandOutcome::Unsupported => match self {
                Self::Failed => None,
                _ => Some(Self::Failed),
            },
        }
    }
}

/// Apply the metadata fields carried by a device sync.
pub fn apply_sync_metadata(device: &mut DeviceRecord, update: &DeviceSyncUpdate) {
    device.facts = update.facts.clone();
    if let Some(token) = &update.manifest_token {
        device.manifest_token = Some(token.clone());
    }
    if let Some(token) = &update.status_token {
        device.last_status_token = Some(token.clone());
    }
    if let Some(statuses) = &update.statuses {
        device.statuses = statuses.clone();
    }
    device.last_error = update.last_error.clone();
    device.last_check_in_at = Some(update.now);
}

/// The phase of an enrollment session derived from its nullable lifecycle columns.
///
/// Keeping this derivation in one place prevents the SQL backends and handlers
/// from disagreeing about illegal combinations such as a consumed session
/// without a device identity.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EnrollmentSessionPhase {
    Pending,
    Approved,
    Consumed,
}

impl EnrollmentSessionPhase {
    pub fn of(session: &EnrollmentSessionRecord) -> Self {
        if session.consumed_at.is_some() {
            Self::Consumed
        } else if session.approved_at.is_some() {
            Self::Approved
        } else {
            Self::Pending
        }
    }
}

/// The pure outcome of validating an enrollment completion against a session.
#[derive(Clone, Debug, PartialEq)]
#[allow(clippy::large_enum_variant)]
pub enum EnrollmentCompleteCheck {
    /// The session is ready to be claimed and the device created.
    Ready,
    /// This exact session and device already completed; return the stored result.
    AlreadyEnrolled,
    /// Completion is rejected with the given public outcome.
    Reject(EnrollmentCompleteOutcome),
}

/// Decide whether a completion request may claim the session, without I/O.
pub fn check_enrollment_completion(
    session: &EnrollmentSessionRecord,
    completion: &EnrollmentCompletion,
) -> EnrollmentCompleteCheck {
    if session.csr_public_key_sha256 != completion.csr_public_key_sha256 {
        return EnrollmentCompleteCheck::Reject(EnrollmentCompleteOutcome::CsrMismatch);
    }
    if session.mode != completion.mode {
        return EnrollmentCompleteCheck::Reject(EnrollmentCompleteOutcome::ModeMismatch);
    }
    match EnrollmentSessionPhase::of(session) {
        EnrollmentSessionPhase::Consumed => {
            if session.device_id.as_ref() == Some(&completion.device_id) {
                EnrollmentCompleteCheck::AlreadyEnrolled
            } else {
                EnrollmentCompleteCheck::Reject(EnrollmentCompleteOutcome::SessionConsumed)
            }
        }
        EnrollmentSessionPhase::Pending | EnrollmentSessionPhase::Approved => {
            if session.expires_at <= completion.now {
                EnrollmentCompleteCheck::Reject(EnrollmentCompleteOutcome::SessionExpired)
            } else {
                EnrollmentCompleteCheck::Ready
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use android_dm_policy::ManagementMode;
    use android_dm_protocol::{CertificateId, DeviceId};
    use mttx_domain::{TenantId, Timestamp};

    #[test]
    fn command_state_machine_is_exhaustive_and_terminal_is_absorbing() {
        let states = [
            CommandState::Queued,
            CommandState::Delivered,
            CommandState::Acknowledged,
            CommandState::Completed,
            CommandState::Failed,
            CommandState::Cancelled,
        ];
        for state in states {
            assert_eq!(CommandState::parse(state.as_str()), Some(state));
            assert_eq!(
                state.delivered(),
                (state == CommandState::Queued).then_some(CommandState::Delivered)
            );
            if state.is_terminal() {
                for outcome in [
                    CommandOutcome::Received,
                    CommandOutcome::Completed,
                    CommandOutcome::Failed,
                    CommandOutcome::Unsupported,
                ] {
                    assert_eq!(
                        state.acknowledged(outcome),
                        None,
                        "terminal {state:?} accepted {outcome:?}"
                    );
                }
            } else {
                assert_eq!(
                    state.acknowledged(CommandOutcome::Completed),
                    Some(CommandState::Completed)
                );
                assert_eq!(
                    state.acknowledged(CommandOutcome::Failed),
                    Some(CommandState::Failed)
                );
                assert_eq!(
                    state.acknowledged(CommandOutcome::Unsupported),
                    Some(CommandState::Failed)
                );
            }
        }
        assert_eq!(
            CommandState::Queued.acknowledged(CommandOutcome::Received),
            Some(CommandState::Acknowledged)
        );
        assert_eq!(
            CommandState::Delivered.acknowledged(CommandOutcome::Received),
            Some(CommandState::Acknowledged)
        );
        assert_eq!(
            CommandState::Acknowledged.acknowledged(CommandOutcome::Received),
            None
        );
        assert_eq!(
            CommandState::Completed.acknowledged(CommandOutcome::Completed),
            None
        );
        assert_eq!(
            CommandState::Failed.acknowledged(CommandOutcome::Failed),
            None
        );
    }

    #[test]
    fn enrollment_completion_follows_session_phase_and_identity() {
        use crate::android::{CertificateKind, NewIssuedCertificate};
        use android_dm_protocol::EnrollmentSessionId;

        let tenant = TenantId::generate();
        let session_id = EnrollmentSessionId::generate();
        let device_id = DeviceId::generate();
        let now = Timestamp::UNIX_EPOCH.add_seconds(100);
        let certificate = |device_id: &DeviceId| NewIssuedCertificate {
            id: CertificateId::generate(),
            tenant_id: tenant.clone(),
            device_id: Some(device_id.clone()),
            serial: "serial".to_owned(),
            issuer_id: "issuer".to_owned(),
            kind: CertificateKind::Device,
            certificate_chain_pem: "chain".to_owned(),
            csr_public_key_sha256: Some("csr".to_owned()),
            issued_at: now,
            expires_at: now.add_days(90),
            activated_at: Some(now),
        };
        let session = |consumed: bool| EnrollmentSessionRecord {
            id: session_id.clone(),
            tenant_id: tenant.clone(),
            mode: ManagementMode::DeviceOwner,
            csr_public_key_sha256: "csr".to_owned(),
            pkce_challenge: "challenge".to_owned(),
            state: "state".to_owned(),
            token_sha256: None,
            email: None,
            code_sha256: None,
            approver: None,
            expires_at: now.add_minutes(10),
            approved_at: None,
            consumed_at: consumed.then_some(now),
            device_id: consumed.then(|| device_id.clone()),
            certificate_id: consumed.then(CertificateId::generate),
            created_at: Timestamp::UNIX_EPOCH,
        };
        let completion = |device: &DeviceId| EnrollmentCompletion {
            session_id: session_id.clone(),
            device_id: device.clone(),
            mode: ManagementMode::DeviceOwner,
            csr_public_key_sha256: "csr".to_owned(),
            certificate: certificate(device),
            approved_by: None,
            token_sha256: None,
            now,
        };

        assert_eq!(
            EnrollmentSessionPhase::of(&session(false)),
            EnrollmentSessionPhase::Pending
        );
        assert_eq!(
            EnrollmentSessionPhase::of(&session(true)),
            EnrollmentSessionPhase::Consumed
        );
        assert_eq!(
            check_enrollment_completion(&session(false), &completion(&device_id)),
            EnrollmentCompleteCheck::Ready
        );
        assert_eq!(
            check_enrollment_completion(&session(true), &completion(&device_id)),
            EnrollmentCompleteCheck::AlreadyEnrolled
        );
        assert_eq!(
            check_enrollment_completion(&session(true), &completion(&DeviceId::generate())),
            EnrollmentCompleteCheck::Reject(EnrollmentCompleteOutcome::SessionConsumed)
        );

        let mut wrong_csr = completion(&device_id);
        wrong_csr.csr_public_key_sha256 = "other".to_owned();
        assert_eq!(
            check_enrollment_completion(&session(false), &wrong_csr),
            EnrollmentCompleteCheck::Reject(EnrollmentCompleteOutcome::CsrMismatch)
        );
        let mut wrong_mode = completion(&device_id);
        wrong_mode.mode = ManagementMode::WorkProfile;
        assert_eq!(
            check_enrollment_completion(&session(false), &wrong_mode),
            EnrollmentCompleteCheck::Reject(EnrollmentCompleteOutcome::ModeMismatch)
        );
        let mut late = completion(&device_id);
        late.now = now.add_seconds(3_600);
        assert_eq!(
            check_enrollment_completion(&session(false), &late),
            EnrollmentCompleteCheck::Reject(EnrollmentCompleteOutcome::SessionExpired)
        );
    }
}
