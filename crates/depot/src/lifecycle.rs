//! Pure state transitions for the Android device and command lifecycle.
//!
//! Keeping the rules here means the SQLite and MySQL depots share one
//! executable specification. The backends only persist the result of a
//! transition; they do not decide whether a transition is legal.

use android_dm_protocol::{CommandAck, CommandId, CommandOutcome};
use mttx_domain::Timestamp;

use crate::android::{
    DeviceRecord, DeviceState, DeviceSyncUpdate, EnrollmentCompleteOutcome, EnrollmentCompletion,
    EnrollmentSessionRecord, UnenrollCancelOutcome, UnenrollQueueOutcome,
};

/// The lifecycle state of an unenroll command row.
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
            CommandOutcome::Failed => match self {
                Self::Failed => None,
                _ => Some(Self::Failed),
            },
        }
    }
}

/// The phase visible in a device's unenroll fields. This is derived from the
/// record so readers do not have to reason about nullable timestamps ad hoc.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnenrollPhase {
    None,
    Requested,
    Delivered,
    Acknowledged,
    Completed,
    Cancelled,
}

impl UnenrollPhase {
    pub fn of(device: &DeviceRecord) -> Self {
        if device.state == DeviceState::Unenrolled
            || device.state == DeviceState::UnenrollUnconfirmed
            || device.unenroll_completed_at.is_some()
        {
            return Self::Completed;
        }
        if device.unenroll_command_id.is_none() && device.unenroll_cancelled_at.is_some() {
            return Self::Cancelled;
        }
        if device.unenroll_acknowledged_at.is_some() {
            return Self::Acknowledged;
        }
        if device.unenroll_delivered_at.is_some() {
            return Self::Delivered;
        }
        if device.unenroll_command_id.is_some() || device.unenroll_requested_at.is_some() {
            return Self::Requested;
        }
        Self::None
    }

    /// Only an idle or previously failed/cancelled device can be queued.
    pub fn accepts_new_request(self) -> bool {
        matches!(self, Self::None | Self::Cancelled)
    }
}

/// Why queueing an unenroll request was rejected.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QueueUnenrollBlock {
    InvalidState,
    AlreadyQueued,
}

/// Why cancelling an unenroll request was rejected.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CancelUnenrollBlock {
    InvalidState,
}

/// Decide whether a new unenroll request may be queued.
pub fn validate_queue_unenroll(
    device: &DeviceRecord,
    active_command: bool,
) -> Result<(), QueueUnenrollBlock> {
    if device.state != DeviceState::Enrolled {
        return Err(QueueUnenrollBlock::InvalidState);
    }
    if active_command {
        return Err(QueueUnenrollBlock::AlreadyQueued);
    }
    Ok(())
}

/// Apply a queued unenroll request to the device record.
pub fn apply_queued_unenroll(
    device: &mut DeviceRecord,
    command_id: CommandId,
    factory_reset: bool,
    now: Timestamp,
) {
    device.unenroll_command_id = Some(command_id);
    device.unenroll_factory_reset = factory_reset;
    device.unenroll_requested_at = Some(now);
    device.unenroll_delivered_at = None;
    device.unenroll_acknowledged_at = None;
    device.unenroll_completed_at = None;
    device.unenroll_cancelled_at = None;
}

/// Decide whether an in-flight unenroll request may be cancelled, returning
/// the command that must be marked cancelled in the same transaction.
pub fn validate_cancel_unenroll(device: &DeviceRecord) -> Result<CommandId, CancelUnenrollBlock> {
    if device.unenroll_delivered_at.is_some()
        || device.unenroll_acknowledged_at.is_some()
        || device.unenroll_completed_at.is_some()
        || device.state != DeviceState::Enrolled
    {
        return Err(CancelUnenrollBlock::InvalidState);
    }
    device
        .unenroll_command_id
        .clone()
        .ok_or(CancelUnenrollBlock::InvalidState)
}

/// Apply a cancelled unenroll request to the device record.
pub fn apply_cancelled_unenroll(device: &mut DeviceRecord, now: Timestamp) {
    device.unenroll_command_id = None;
    device.unenroll_factory_reset = false;
    device.unenroll_requested_at = None;
    device.unenroll_delivered_at = None;
    device.unenroll_acknowledged_at = None;
    device.unenroll_cancelled_at = Some(now);
}

/// Record that the device fetched the current unenroll command.
pub fn apply_command_delivery(device: &mut DeviceRecord, command_id: &CommandId, now: Timestamp) {
    if device
        .unenroll_command_id
        .as_ref()
        .is_some_and(|current| current == command_id)
        && device.unenroll_delivered_at.is_none()
    {
        device.unenroll_delivered_at = Some(now);
    }
}

/// Apply a device acknowledgement to the device's unenroll fields.
pub fn apply_command_acknowledgement(device: &mut DeviceRecord, ack: &CommandAck, now: Timestamp) {
    if device.unenroll_command_id.as_ref() != Some(&ack.id) {
        return;
    }
    match ack.outcome {
        CommandOutcome::Received => {
            device.state = DeviceState::Unenrolling;
            if device.unenroll_acknowledged_at.is_none() {
                device.unenroll_acknowledged_at = Some(now);
            }
        }
        CommandOutcome::Completed => {
            device.state = DeviceState::Unenrolled;
            device.unenroll_completed_at = Some(now);
        }
        CommandOutcome::Failed => {}
    }
}

/// Mark a device unenrolled after either the device or its user reports it.
pub fn apply_unenrolled(device: &mut DeviceRecord, now: Timestamp) {
    device.state = DeviceState::Unenrolled;
    device.unenroll_completed_at = Some(now);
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

/// Map a queue rejection into the depot outcome shared by both backends.
pub fn queue_outcome(rejection: QueueUnenrollBlock, device: DeviceRecord) -> UnenrollQueueOutcome {
    match rejection {
        QueueUnenrollBlock::InvalidState => UnenrollQueueOutcome::InvalidState(device),
        QueueUnenrollBlock::AlreadyQueued => UnenrollQueueOutcome::AlreadyQueued(device),
    }
}

/// Map a cancel rejection into the depot outcome shared by both backends.
pub fn cancel_outcome(
    _rejection: CancelUnenrollBlock,
    device: DeviceRecord,
) -> UnenrollCancelOutcome {
    UnenrollCancelOutcome::InvalidState(device)
}

#[cfg(test)]
mod tests {
    use super::*;
    use android_dm_policy::{DeviceFacts, ManagementMode};
    use android_dm_protocol::{CertificateId, DeviceId};
    use mttx_domain::{Email, TenantId};

    fn device() -> DeviceRecord {
        DeviceRecord {
            id: DeviceId::generate(),
            tenant_id: TenantId::generate(),
            mode: ManagementMode::WorkProfile,
            state: DeviceState::Enrolled,
            user_unenroll_allowed: true,
            facts: DeviceFacts::default(),
            manifest_token: None,
            last_status_token: None,
            statuses: Vec::new(),
            last_error: None,
            current_certificate_id: Some(CertificateId::generate()),
            pending_certificate_id: None,
            csr_public_key_sha256: None,
            approved_by: Some(Email::parse("admin@example.test").unwrap()),
            enrolled_at: Timestamp::UNIX_EPOCH,
            last_check_in_at: None,
            unenroll_command_id: None,
            unenroll_factory_reset: false,
            unenroll_requested_at: None,
            unenroll_delivered_at: None,
            unenroll_acknowledged_at: None,
            unenroll_completed_at: None,
            unenroll_cancelled_at: None,
            created_at: Timestamp::UNIX_EPOCH,
        }
    }

    fn ack(id: &CommandId, outcome: CommandOutcome) -> CommandAck {
        CommandAck {
            id: id.clone(),
            outcome,
            detail: None,
        }
    }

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
    fn unenroll_lifecycle_transitions_and_guards() {
        let mut device = device();
        let now = Timestamp::UNIX_EPOCH.add_seconds(10);
        let command = CommandId::generate();
        assert_eq!(UnenrollPhase::of(&device), UnenrollPhase::None);
        assert!(validate_queue_unenroll(&device, false).is_ok());
        assert_eq!(
            validate_queue_unenroll(&device, true),
            Err(QueueUnenrollBlock::AlreadyQueued)
        );

        apply_queued_unenroll(&mut device, command.clone(), true, now);
        assert_eq!(UnenrollPhase::of(&device), UnenrollPhase::Requested);
        assert_eq!(validate_cancel_unenroll(&device), Ok(command.clone()));

        apply_command_delivery(&mut device, &command, now.add_seconds(1));
        assert_eq!(UnenrollPhase::of(&device), UnenrollPhase::Delivered);
        assert_eq!(
            validate_cancel_unenroll(&device),
            Err(CancelUnenrollBlock::InvalidState)
        );

        apply_cancelled_unenroll(&mut device, now.add_seconds(2));
        assert_eq!(UnenrollPhase::of(&device), UnenrollPhase::Cancelled);
        assert!(validate_queue_unenroll(&device, false).is_ok());

        let second = CommandId::generate();
        apply_queued_unenroll(&mut device, second.clone(), false, now.add_seconds(3));
        apply_command_delivery(&mut device, &second, now.add_seconds(4));
        apply_command_acknowledgement(
            &mut device,
            &ack(&second, CommandOutcome::Received),
            now.add_seconds(5),
        );
        assert_eq!(device.state, DeviceState::Unenrolling);
        assert_eq!(UnenrollPhase::of(&device), UnenrollPhase::Acknowledged);
        assert_eq!(
            validate_queue_unenroll(&device, false),
            Err(QueueUnenrollBlock::InvalidState)
        );
        apply_command_acknowledgement(
            &mut device,
            &ack(&second, CommandOutcome::Completed),
            now.add_seconds(6),
        );
        assert_eq!(device.state, DeviceState::Unenrolled);
        assert_eq!(UnenrollPhase::of(&device), UnenrollPhase::Completed);
        assert_eq!(
            validate_queue_unenroll(&device, false),
            Err(QueueUnenrollBlock::InvalidState)
        );
    }

    #[test]
    fn stale_ack_for_another_command_does_not_change_device() {
        let mut device = device();
        let command = CommandId::generate();
        apply_queued_unenroll(&mut device, command, false, Timestamp::UNIX_EPOCH);
        let before = device.clone();
        let other = CommandId::generate();
        apply_command_acknowledgement(
            &mut device,
            &ack(&other, CommandOutcome::Completed),
            Timestamp::UNIX_EPOCH.add_seconds(1),
        );
        assert_eq!(device, before);
    }

    #[test]
    fn failed_command_is_ignored_by_device_and_allows_retry() {
        let mut device = device();
        let command = CommandId::generate();
        let now = Timestamp::UNIX_EPOCH;
        apply_queued_unenroll(&mut device, command.clone(), false, now);
        apply_command_acknowledgement(
            &mut device,
            &ack(&command, CommandOutcome::Failed),
            now.add_seconds(1),
        );
        assert_eq!(device.state, DeviceState::Enrolled);
        assert!(validate_queue_unenroll(&device, false).is_ok());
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
