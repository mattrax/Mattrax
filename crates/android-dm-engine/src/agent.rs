//! The Android agent's lifecycle and enrollment as a sans-IO machine.
//!
//! [`step`] is pure. It reads the stored state, one event and [`Cx`], and
//! returns the next state and the effects the shell must run. The shell runs
//! each effect, persists the new state before running the next effect, and
//! feeds the result back as an event. Facts the shell reads (the management
//! role, network, discovery document) enter as events, so every decision about
//! enrolling is made here and is testable without a device.

use android_dm_policy::ManagementMode;
use android_dm_protocol::envelope;
use android_dm_protocol::{
    DeviceDescriptor, DeviceId, DiscoveryDocument, EnrollCallback, EnrollmentCompleteRequest,
    EnrollmentCompleteResponse, EnrollmentSessionId, EnrollmentStartRequest,
    EnrollmentStartResponse, MDM_PREFIX, ROUTE_ENROLL_SESSIONS, ServerOrigin,
};
use mttx_domain::{Email, TenantId, Timestamp};
use mttx_machine::{Cx, Kind, Machine, Next, transitions};
use serde::{Deserialize, Serialize};

use crate::error::EngineError;
use crate::platform::{KeyBacking, Notification, ScheduledWork};

const DEFAULT_SYNC_INTERVAL_MINUTES: u32 = 60;

/// The persisted enrolled device identity.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct EnrollmentState {
    pub device_id: DeviceId,
    pub tenant_id: TenantId,
    pub tenant_name: String,
    pub mode: ManagementMode,
    pub key_alias: String,
    pub backing: KeyBacking,
    pub server_url: String,
    pub server_key_id: String,
    pub server_public_key_spki_b64: String,
    pub enrolled_at: Timestamp,
}

/// The stored state of the agent. Exactly one variant at a time.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Kind)]
#[expect(
    clippy::large_enum_variant,
    reason = "one variant per state keeps each state's data in its own type; the enum is stored once"
)]
pub(crate) enum AgentState {
    /// Never enrolled, or enrollment was abandoned.
    #[default]
    Unenrolled,
    /// An enrollment is in progress.
    Enrolling(EnrollFlow),
    /// Enrolled and managed.
    Enrolled(EnrollmentState),
    /// Unenroll is in progress: settings are being released and the server told.
    Unenrolling(EnrollmentState),
    /// The device was wiped. Enrolling again starts fresh.
    Wiped,
}

impl EnrollFlow {
    /// The device key this step holds, if the enrollment has created one.
    pub(crate) fn key(&self) -> Option<&KeyFacts> {
        match self {
            Self::Discovering { .. } | Self::GeneratingKey(_) => None,
            Self::Signing { key, .. } | Self::Starting { key, .. } => Some(key),
            Self::AwaitingApproval(pending)
            | Self::Approved(pending)
            | Self::Completing(pending) => Some(&pending.key),
        }
    }
}

impl AgentState {
    /// The enrolled identity, when the agent is enrolled or still releasing.
    pub(crate) fn enrollment(&self) -> Option<&EnrollmentState> {
        match self {
            Self::Enrolled(enrollment) | Self::Unenrolling(enrollment) => Some(enrollment),
            _ => None,
        }
    }
}

/// The steps of an enrollment. Each variant carries what that step needs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Kind)]
pub(crate) enum EnrollFlow {
    /// Discovery is running in the shell.
    Discovering {
        target: DiscoveryTarget,
        requested: Option<ManagementMode>,
        device: DeviceDescriptor,
        role: Option<ManagementMode>,
    },
    /// The device key is being created.
    GeneratingKey(Plan),
    /// The start request is being signed.
    Signing { plan: Plan, key: KeyFacts },
    /// The start request is in flight.
    Starting { plan: Plan, key: KeyFacts },
    /// Waiting for the person to approve in the browser.
    AwaitingApproval(Pending),
    /// Approved. The completion proof is being signed.
    Approved(Pending),
    /// The completion request is in flight.
    Completing(Pending),
}

/// What an enrollment discovers its tenant, server key and mode from.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum DiscoveryTarget {
    /// A work email, through its domain's DNS record.
    Email(Email),
    /// The tenant's enrollment URL, from the server it names.
    Tenant {
        server_url: ServerOrigin,
        tenant: TenantId,
        key_pin: Option<String>,
    },
}

/// Who an enrollment is for: the tenant its URL names, or the work email.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Identity {
    Tenant(TenantId),
    Email(Email),
}

impl Identity {
    pub(crate) fn tenant(&self) -> Option<&TenantId> {
        match self {
            Self::Tenant(tenant) => Some(tenant),
            Self::Email(_) => None,
        }
    }

    pub(crate) fn email(&self) -> Option<&Email> {
        match self {
            Self::Email(email) => Some(email),
            Self::Tenant(_) => None,
        }
    }
}

/// The discovery request the shell sends.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum DiscoveryQuery {
    /// Look up `androidenrollment.<domain>`, then ask that server.
    Domain(String),
    /// Ask `server_url` which tenant its enrollment URL names.
    Tenant {
        server_url: ServerOrigin,
        tenant: TenantId,
    },
}

/// What an enrollment will do. Discovery has succeeded before a plan exists.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Plan {
    pub mode: ManagementMode,
    pub device: DeviceDescriptor,
    pub identity: Identity,
    pub key_pin: Option<String>,
    pub discovery: DiscoveryDocument,
}

/// The device key created for an enrollment.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct KeyFacts {
    pub alias: String,
    pub public_key_spki_b64: String,
    pub backing: KeyBacking,
}

/// An enrollment the server has accepted, waiting for its approval.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Pending {
    pub plan: Plan,
    pub key: KeyFacts,
    pub session_id: EnrollmentSessionId,
    pub tenant_id: TenantId,
    pub user_code: String,
    pub authorization_url: String,
    pub expires_at: Timestamp,
    pub server_key_id: String,
    pub server_public_key_spki_b64: String,
    pub complete_url: String,
}

/// The enroll request, as the shell received it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum EnrollRequest {
    /// The tenant's enrollment URL, split into its server and tenant.
    Url {
        server_url: ServerOrigin,
        tenant: TenantId,
        key_pin: Option<String>,
        mode: Option<ManagementMode>,
    },
    Email {
        email: Email,
        mode: Option<ManagementMode>,
    },
}

/// Everything that can happen to the agent.
#[derive(Clone, Debug, PartialEq, Eq, Kind)]
pub(crate) enum Event {
    /// The person or provisioning asked to enroll. The shell reads the role and
    /// network before stepping, and passes them as facts.
    Enroll {
        request: EnrollRequest,
        device: DeviceDescriptor,
        role: Option<ManagementMode>,
        online: bool,
    },
    /// Discovery finished, or failed.
    Discovered(Result<DiscoveryDocument, EngineError>),
    /// The device key was created, or failed.
    KeyReady(Result<KeyFacts, EngineError>),
    /// A signature finished, or failed.
    Signed(Result<Vec<u8>, EngineError>),
    /// The shell started again with an enrollment in progress. An approval
    /// still waiting for its callback is kept; any other step's answer was
    /// lost with the process, so the enrollment stops.
    Restarted,
    /// The server answered the start request.
    Started(Result<EnrollmentStartResponse, EngineError>),
    /// The browser called back with the approval.
    Callback(EnrollCallback),
    /// The server answered the completion request.
    Completed(Result<EnrollmentCompleteResponse, EngineError>),
    /// The person or the server asked to unenroll.
    Unenroll,
    /// Unenroll finished on the shell: settings released, server told.
    Released,
    /// The device was wiped.
    Wipe,
}

/// Work the shell does for the machine. Results come back as [`Event`]s.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Effect {
    /// Create a device key. Answers [`Event::KeyReady`].
    GenerateKey,
    /// Find the tenant. Answers [`Event::Discovered`].
    Discover(DiscoveryQuery),
    /// Sign with a device key. Answers [`Event::Signed`].
    Sign {
        alias: String,
        message: Vec<u8>,
    },
    /// POST the start request. Answers [`Event::Started`].
    Start {
        url: String,
        request: EnrollmentStartRequest,
    },
    /// POST the completion request. Answers [`Event::Completed`].
    Complete {
        url: String,
        request: EnrollmentCompleteRequest,
    },
    /// Delete a device key that no enrollment will use.
    DeleteKey {
        alias: String,
    },
    /// Record the reason an enrollment or unenroll stopped.
    RecordError(EngineError),
    /// Clear the previous enrollment's managed data before the first sync.
    ResetManaged,
    Schedule(ScheduledWork),
    Notify(Notification),
    /// Run the first sync now that the device is enrolled.
    FirstSync,
}

/// The agent machine.
pub(crate) struct Agent;

transitions! {
    Agent {
        _ : Enroll => Enrolling,
        Unenrolled : Enroll => Enrolling,
        Wiped : Enroll => Enrolling,
        Enrolling : Discovered => Enrolling,
        Enrolling : Restarted => Enrolling,
        Enrolling : Restarted => Unenrolled,
        Enrolling : KeyReady => Enrolling,
        Enrolling : Signed => Enrolling,
        Enrolling : Started => Enrolling,
        Enrolling : Callback => Enrolling,
        Enrolling : Completed => Enrolled,
        Enrolling : Discovered => Unenrolled,
        Enrolling : KeyReady => Unenrolled,
        Enrolling : Signed => Unenrolled,
        Enrolling : Started => Unenrolled,
        Enrolling : Callback => Unenrolled,
        Enrolling : Completed => Unenrolled,
        Enrolled : Unenroll => Unenrolling,
        Unenrolling : Unenroll => Unenrolling,
        Unenrolling : Released => Unenrolled,
        Enrolled : Wipe => Wiped,
        Unenrolling : Wipe => Wiped,
    }
}

impl Machine for Agent {
    type State = AgentState;
    type Event = Event;
    type Effect = Effect;
    type Error = EngineError;

    fn step(
        state: Option<&AgentState>,
        event: Event,
        cx: &Cx<'_>,
    ) -> Result<Next<Self>, EngineError> {
        let state = state.cloned().unwrap_or(AgentState::Unenrolled);
        match (state, event) {
            (
                AgentState::Unenrolled | AgentState::Wiped,
                Event::Enroll {
                    request,
                    device,
                    role,
                    online,
                },
            ) => start_enrollment(request, device, role, online),
            (AgentState::Enrolling(EnrollFlow::AwaitingApproval(pending)), Event::Restarted) => {
                Ok(next(
                    AgentState::Enrolling(EnrollFlow::AwaitingApproval(pending)),
                    Vec::new(),
                ))
            }
            (AgentState::Enrolling(flow), Event::Restarted) => {
                let key = flow.key().cloned();
                Ok(abort(
                    key.as_ref(),
                    EngineError::new("enrollment_interrupted", "the enrollment was interrupted"),
                ))
            }
            (state, Event::Callback(_)) if !matches!(state, AgentState::Enrolling(_)) => {
                Err(EngineError::new(
                    "no_enrollment_in_progress",
                    "no browser enrollment is in progress",
                ))
            }
            (AgentState::Enrolling(flow), event) => step_enrollment(flow, event, cx),
            (AgentState::Enrolled(enrollment), Event::Unenroll) => {
                Ok(next(AgentState::Unenrolling(enrollment), Vec::new()))
            }
            (AgentState::Unenrolling(enrollment), Event::Unenroll) => {
                Ok(next(AgentState::Unenrolling(enrollment), Vec::new()))
            }
            (AgentState::Unenrolling(enrollment), Event::Released) => Ok(next(
                AgentState::Unenrolled,
                vec![
                    Effect::ResetManaged,
                    Effect::DeleteKey {
                        alias: enrollment.key_alias,
                    },
                ],
            )),
            (
                AgentState::Enrolled(enrollment) | AgentState::Unenrolling(enrollment),
                Event::Wipe,
            ) => Ok(next(
                AgentState::Wiped,
                vec![
                    Effect::ResetManaged,
                    Effect::DeleteKey {
                        alias: enrollment.key_alias,
                    },
                ],
            )),
            (AgentState::Enrolled(_), Event::Enroll { .. }) => Err(EngineError::new(
                "already_enrolled",
                "the device is already enrolled",
            )),
            (AgentState::Unenrolled | AgentState::Wiped, Event::Unenroll) => {
                Err(EngineError::new("not_enrolled", "device is not enrolled"))
            }
            (_, _) => Err(EngineError::new(
                "invalid_state",
                "the event does not apply in the current state",
            )),
        }
    }
}

fn next(state: AgentState, effects: Vec<Effect>) -> Next<Agent> {
    Next::new(Some(state), effects)
}

/// Stops an enrollment: the state returns to unenrolled, the key it created is
/// deleted, and the reason is recorded.
fn abort(key: Option<&KeyFacts>, error: EngineError) -> Next<Agent> {
    let mut effects = Vec::new();
    if let Some(key) = key {
        effects.push(Effect::DeleteKey {
            alias: key.alias.clone(),
        });
    }
    effects.push(Effect::RecordError(error));
    next(AgentState::Unenrolled, effects)
}

fn start_enrollment(
    request: EnrollRequest,
    device: DeviceDescriptor,
    role: Option<ManagementMode>,
    online: bool,
) -> Result<Next<Agent>, EngineError> {
    if !online {
        return Err(EngineError::new(
            "offline",
            "The device has no network connection.",
        ));
    }
    match request {
        EnrollRequest::Url {
            server_url,
            tenant,
            key_pin,
            mode,
        } => Ok(next(
            AgentState::Enrolling(EnrollFlow::Discovering {
                target: DiscoveryTarget::Tenant {
                    server_url: server_url.clone(),
                    tenant: tenant.clone(),
                    key_pin,
                },
                requested: mode,
                device,
                role,
            }),
            vec![Effect::Discover(DiscoveryQuery::Tenant {
                server_url,
                tenant,
            })],
        )),
        EnrollRequest::Email { email, mode } => {
            let domain = email
                .as_str()
                .split_once('@')
                .map(|(_, domain)| domain.to_ascii_lowercase())
                .ok_or_else(|| {
                    EngineError::new("invalid_email", "The email address has no domain part.")
                })?;
            Ok(next(
                AgentState::Enrolling(EnrollFlow::Discovering {
                    target: DiscoveryTarget::Email(email),
                    requested: mode,
                    device,
                    role,
                }),
                vec![Effect::Discover(DiscoveryQuery::Domain(domain))],
            ))
        }
    }
}

fn step_enrollment(
    flow: EnrollFlow,
    event: Event,
    cx: &Cx<'_>,
) -> Result<Next<Agent>, EngineError> {
    let enrolling =
        |flow: EnrollFlow, effects: Vec<Effect>| Ok(next(AgentState::Enrolling(flow), effects));
    match (flow, event) {
        (
            EnrollFlow::Discovering {
                target,
                requested,
                device,
                role,
            },
            Event::Discovered(result),
        ) => {
            let (discovery, mode) = match result.and_then(|discovery| {
                check_discovered(&target, &discovery)?;
                select_mode(requested, role, &discovery).map(|mode| (discovery, mode))
            }) {
                Ok(selected) => selected,
                Err(error) => return Ok(abort(None, error)),
            };
            let (identity, key_pin) = match target {
                DiscoveryTarget::Email(email) => (Identity::Email(email), None),
                DiscoveryTarget::Tenant {
                    tenant, key_pin, ..
                } => (Identity::Tenant(tenant), key_pin),
            };
            let plan = Plan {
                mode,
                device,
                identity,
                key_pin,
                discovery,
            };
            enrolling(EnrollFlow::GeneratingKey(plan), vec![Effect::GenerateKey])
        }
        (EnrollFlow::GeneratingKey(plan), Event::KeyReady(result)) => match result {
            Ok(key) => {
                let message = envelope::enrollment_start_transcript(
                    plan.mode,
                    &key.public_key_spki_b64,
                    &plan.device,
                    plan.identity.tenant(),
                    plan.identity.email().map(Email::as_str),
                );
                let alias = key.alias.clone();
                enrolling(
                    EnrollFlow::Signing { plan, key },
                    vec![Effect::Sign { alias, message }],
                )
            }
            Err(error) => Ok(abort(None, error)),
        },
        (EnrollFlow::Signing { plan, key }, Event::Signed(result)) => match result {
            Ok(signature) => {
                let request = EnrollmentStartRequest {
                    mode: plan.mode,
                    device_public_key_spki_b64: key.public_key_spki_b64.clone(),
                    device: plan.device.clone(),
                    proof: envelope::encode_signature(&signature),
                    tenant: plan.identity.tenant().cloned(),
                    email: plan.identity.email().cloned(),
                };
                let url = plan.discovery.enrollment_session_url.clone();
                enrolling(
                    EnrollFlow::Starting { plan, key },
                    vec![Effect::Start { url, request }],
                )
            }
            Err(error) => Ok(abort(Some(&key), error)),
        },
        (EnrollFlow::Starting { plan, key }, Event::Started(result)) => {
            match result.and_then(|response| verify_started(&plan, &response).map(|()| response)) {
                Ok(response) => {
                    let complete_url = join_mdm(
                        &plan.discovery.server_url,
                        &format!("{ROUTE_ENROLL_SESSIONS}/{}/complete", response.session_id),
                    );
                    let pending = Pending {
                        plan,
                        key,
                        session_id: response.session_id,
                        tenant_id: response.tenant_id,
                        user_code: response.user_code,
                        authorization_url: response.authorization_url,
                        expires_at: response.expires_at,
                        server_key_id: response.server_key_id,
                        server_public_key_spki_b64: response.server_public_key_spki_b64,
                        complete_url,
                    };
                    enrolling(EnrollFlow::AwaitingApproval(pending), Vec::new())
                }
                Err(error) => Ok(abort(Some(&key), error)),
            }
        }
        (EnrollFlow::AwaitingApproval(pending), Event::Callback(callback)) => {
            if callback.id != pending.session_id {
                return Err(EngineError::new(
                    "enrollment_session_mismatch",
                    "callback does not match the enrollment session",
                ));
            }
            let now_millis =
                i64::try_from(cx.now.unix_timestamp_nanos() / 1_000_000).unwrap_or(i64::MAX);
            if pending.expires_at.unix_millis() <= now_millis {
                return Ok(abort(
                    Some(&pending.key),
                    EngineError::new("enrollment_expired", "enrollment session has expired"),
                ));
            }
            let message = match proof_input(&pending) {
                Ok(message) => message,
                Err(error) => return Ok(abort(Some(&pending.key), error)),
            };
            let alias = pending.key.alias.clone();
            enrolling(
                EnrollFlow::Approved(pending),
                vec![Effect::Sign {
                    alias,
                    message: message.into_bytes(),
                }],
            )
        }
        (EnrollFlow::Approved(pending), Event::Signed(result)) => match result {
            Ok(signature) => {
                let assembled = proof_input(&pending).and_then(|input| {
                    envelope::assemble_enrollment_proof(&input, &signature)
                        .map_err(|error| EngineError::new("invalid_proof", error.to_string()))
                });
                let proof = match assembled {
                    Ok(proof) => proof,
                    Err(error) => return Ok(abort(Some(&pending.key), error)),
                };
                let request = EnrollmentCompleteRequest {
                    tenant_id: pending.tenant_id.clone(),
                    proof,
                };
                let url = pending.complete_url.clone();
                enrolling(
                    EnrollFlow::Completing(pending),
                    vec![Effect::Complete { url, request }],
                )
            }
            Err(error) => Ok(abort(Some(&pending.key), error)),
        },
        (EnrollFlow::Completing(pending), Event::Completed(result)) => {
            match result.and_then(|response| finish(&pending, response)) {
                Ok(enrollment) => {
                    let text = format!("Managed by {}", enrollment.tenant_name);
                    Ok(next(
                        AgentState::Enrolled(enrollment),
                        vec![
                            Effect::ResetManaged,
                            Effect::Schedule(ScheduledWork::PeriodicSync {
                                interval_minutes: DEFAULT_SYNC_INTERVAL_MINUTES,
                            }),
                            Effect::Notify(Notification {
                                id: "mattrax".to_owned(),
                                title: "Mattrax".to_owned(),
                                text,
                                ongoing: true,
                            }),
                            Effect::FirstSync,
                        ],
                    ))
                }
                Err(error) => Ok(abort(Some(&pending.key), error)),
            }
        }
        (_, Event::Enroll { .. }) => Err(EngineError::new(
            "enrollment_in_progress",
            "an enrollment is already in progress",
        )),
        (_, Event::Callback(_)) => Err(EngineError::new(
            "no_enrollment_in_progress",
            "no browser enrollment is in progress",
        )),
        (_, _) => Err(EngineError::new(
            "invalid_state",
            "the event does not apply in the current enrollment step",
        )),
    }
}

fn check_role(role: Option<ManagementMode>, mode: ManagementMode) -> Result<(), EngineError> {
    match role {
        Some(actual) if actual == mode => Ok(()),
        Some(actual) => Err(EngineError::new(
            "management_role_mismatch",
            format!(
                "Android granted the {} management role, but {} was requested.",
                actual.as_str(),
                mode.as_str()
            ),
        )),
        None => Err(EngineError::new(
            "management_role_required",
            format!(
                "The app is not a device owner or profile owner (requested mode: {}).",
                mode.as_str()
            ),
        )),
    }
}

fn select_mode(
    requested: Option<ManagementMode>,
    role: Option<ManagementMode>,
    discovery: &DiscoveryDocument,
) -> Result<ManagementMode, EngineError> {
    let supported = discovery
        .supported_modes
        .iter()
        .map(|mode| mode.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    let mode = match requested {
        Some(mode) => {
            if !discovery.supported_modes.contains(&mode) {
                return Err(EngineError::new(
                    "mode_not_supported",
                    format!(
                        "The organisation does not support the {} management mode (supported: {supported}).",
                        mode.as_str(),
                    ),
                ));
            }
            mode
        }
        None => match role {
            Some(role_mode) if discovery.supported_modes.contains(&role_mode) => role_mode,
            _ if discovery.supported_modes.len() == 1 => discovery.supported_modes[0],
            _ => {
                return Err(EngineError::new(
                    "mode_required",
                    format!("A management mode must be selected (supported: {supported})."),
                ));
            }
        },
    };
    check_role(role, mode)?;
    Ok(mode)
}

/// Checks that a discovery document found by enrollment URL is for the server
/// the URL named, with the key the link pinned.
fn check_discovered(
    target: &DiscoveryTarget,
    discovery: &DiscoveryDocument,
) -> Result<(), EngineError> {
    let DiscoveryTarget::Tenant {
        server_url,
        key_pin,
        ..
    } = target
    else {
        return Ok(());
    };
    let session_url = join_mdm(server_url.as_str(), ROUTE_ENROLL_SESSIONS);
    if discovery.server_url.trim_end_matches('/') != server_url.as_str()
        || discovery.enrollment_session_url != session_url
    {
        return Err(EngineError::new(
            "server_mismatch",
            format!(
                "The server at {server_url} described itself as {}.",
                discovery.server_url
            ),
        ));
    }
    check_key_pin(key_pin.as_deref(), &discovery.server_public_key_spki_b64)
}

/// Checks a server key against the enrollment's key pin, when it has one.
fn check_key_pin(pin: Option<&str>, server_public_key_spki_b64: &str) -> Result<(), EngineError> {
    let Some(pin) = pin else {
        return Ok(());
    };
    let actual = envelope::spki_pin_b64(server_public_key_spki_b64)
        .map_err(|error| EngineError::new("invalid_server_key", error.to_string()))?;
    if actual != pin {
        return Err(EngineError::new(
            "key_pin_mismatch",
            "server management key does not match the enrollment pin",
        ));
    }
    Ok(())
}

fn decode_server_key(server_public_key_spki_b64: &str) -> Result<(), EngineError> {
    envelope::decode_public_key_spki_b64(server_public_key_spki_b64)
        .map(drop)
        .map_err(|error| EngineError::new("invalid_server_key", error.to_string()))
}

/// The input the device key signs to prove it holds the enrolling key.
fn proof_input(pending: &Pending) -> Result<String, EngineError> {
    let (public_key, _) = envelope::decode_public_key_spki_b64(&pending.key.public_key_spki_b64)
        .map_err(|error| EngineError::new("invalid_device_key", error.to_string()))?;
    envelope::enrollment_proof_signing_input(pending.session_id.as_str(), &public_key)
        .map_err(|error| EngineError::new("invalid_device_key", error.to_string()))
}

/// Checks the start response against the key pin and the discovery document.
fn verify_started(plan: &Plan, response: &EnrollmentStartResponse) -> Result<(), EngineError> {
    check_key_pin(
        plan.key_pin.as_deref(),
        &response.server_public_key_spki_b64,
    )?;
    if plan.discovery.server_key_id != response.server_key_id
        || plan.discovery.server_public_key_spki_b64 != response.server_public_key_spki_b64
    {
        return Err(EngineError::new(
            "server_key_mismatch",
            "enrollment server key does not match discovery",
        ));
    }
    decode_server_key(&response.server_public_key_spki_b64)?;
    Ok(())
}

/// Checks the completion response and builds the enrolled identity.
fn finish(
    pending: &Pending,
    response: EnrollmentCompleteResponse,
) -> Result<EnrollmentState, EngineError> {
    let plan = &pending.plan;
    let discovery = &plan.discovery;
    check_key_pin(
        plan.key_pin.as_deref(),
        &response.server_public_key_spki_b64,
    )?;
    if pending.server_key_id != response.server_key_id
        || pending.server_public_key_spki_b64 != response.server_public_key_spki_b64
    {
        return Err(EngineError::new(
            "server_key_mismatch",
            "server returned a different management key",
        ));
    }
    if discovery.tenant_id != response.tenant_id {
        return Err(EngineError::new(
            "tenant_mismatch",
            "server returned a different tenant than discovery",
        ));
    }
    if discovery.server_key_id != response.server_key_id
        || discovery.server_public_key_spki_b64 != response.server_public_key_spki_b64
    {
        return Err(EngineError::new(
            "server_key_mismatch",
            "server returned a different management key than discovery",
        ));
    }
    if response.mode != plan.mode {
        return Err(EngineError::new(
            "mode_mismatch",
            "server returned a different management mode",
        ));
    }
    if pending.tenant_id != response.tenant_id {
        return Err(EngineError::new(
            "tenant_mismatch",
            "server completed the enrollment for a different tenant than it started",
        ));
    }
    decode_server_key(&response.server_public_key_spki_b64)?;
    Ok(EnrollmentState {
        device_id: response.device_id,
        tenant_id: response.tenant_id,
        tenant_name: discovery.tenant_name.clone(),
        mode: response.mode,
        key_alias: pending.key.alias.clone(),
        backing: pending.key.backing,
        server_url: response.server_url,
        server_key_id: response.server_key_id,
        server_public_key_spki_b64: response.server_public_key_spki_b64,
        enrolled_at: response.enrolled_at,
    })
}

/// Joins an origin and a path under the device API prefix.
pub(crate) fn join_mdm(origin: &str, path: &str) -> String {
    let base = origin.trim_end_matches('/');
    let path = path.trim_start_matches('/');
    if base.ends_with(MDM_PREFIX) {
        format!("{base}/{path}")
    } else {
        format!("{base}{MDM_PREFIX}/{path}")
    }
}

#[cfg(test)]
mod tests {
    use android_dm_policy::ManagementMode;
    use android_dm_protocol::{DeviceId, EnrollmentSessionId, envelope};
    use mttx_domain::{EntropyRng, SystemEntropy};
    use mttx_machine::check::{Limits, Spec, Stepped, explore};
    use mttx_machine::{Coverage, Cx};
    use p256::PublicKey;
    use p256::ecdsa::signature::Signer as _;
    use p256::ecdsa::{Signature, SigningKey};
    use p256::elliptic_curve::Generate as _;
    use time::OffsetDateTime;

    use super::*;

    struct NoEntropy;

    impl mttx_machine::Entropy for NoEntropy {
        fn fill_bytes(&self, _dst: &mut [u8]) {}
    }

    /// One agent, stepped by hand, with every step checked against the table.
    struct World {
        coverage: Coverage,
        state: Option<AgentState>,
        now: OffsetDateTime,
    }

    impl World {
        fn new() -> Self {
            Self {
                coverage: Coverage::new::<Agent>(),
                state: Some(AgentState::Unenrolled),
                now: OffsetDateTime::UNIX_EPOCH,
            }
        }

        fn step(&mut self, event: Event) -> Result<Vec<Effect>, EngineError> {
            let cx = Cx {
                now: self.now,
                entropy: &NoEntropy,
            };
            let transition = mttx_machine::run::<Agent>(self.state.as_ref(), event, &cx)?;
            self.coverage
                .record(&transition)
                .expect("every applied step is a row of the table");
            let (_, next) = transition.into_parts();
            self.state = next.state;
            Ok(next.effects)
        }

        fn state(&self) -> &AgentState {
            self.state.as_ref().expect("the agent always has a state")
        }
    }

    struct Fixture {
        device: SigningKey,
        device_spki: String,
        server_key_id: String,
        server_spki: String,
        pin: String,
    }

    fn fixture() -> Fixture {
        let device = SigningKey::generate_from_rng(&mut EntropyRng::new(&SystemEntropy));
        let device_spki =
            envelope::encode_public_key_spki_b64(&PublicKey::from(device.verifying_key()))
                .expect("device spki");
        let (server_key_id, server_spki, _) =
            envelope::generate_server_key(&mut EntropyRng::new(&SystemEntropy), "key_1")
                .expect("server key");
        let pin = envelope::spki_pin_b64(&server_spki).expect("pin");
        Fixture {
            device,
            device_spki,
            server_key_id,
            server_spki,
            pin,
        }
    }

    fn device_descriptor() -> DeviceDescriptor {
        DeviceDescriptor {
            model: "Google Pixel 8".into(),
            os: "Android 15 (SDK 35)".into(),
        }
    }

    fn key(fixture: &Fixture) -> KeyFacts {
        KeyFacts {
            alias: "dev-key-1".into(),
            public_key_spki_b64: fixture.device_spki.clone(),
            backing: KeyBacking::Software,
        }
    }

    fn tenant() -> TenantId {
        TenantId::parse("tnt_01ARZ3NDEKTSV4RRFFQ69G5FAV").expect("tenant id")
    }

    fn server() -> ServerOrigin {
        ServerOrigin::parse("https://mdm.example").expect("origin")
    }

    fn enroll(request: EnrollRequest) -> Event {
        Event::Enroll {
            request,
            device: device_descriptor(),
            role: Some(ManagementMode::DeviceOwner),
            online: true,
        }
    }

    fn started(fixture: &Fixture) -> EnrollmentStartResponse {
        let session_id = EnrollmentSessionId::from_label("ens_1");
        EnrollmentStartResponse {
            authorization_url: format!("https://mdm.example/approvals/{session_id}"),
            session_id,
            tenant_id: tenant(),
            user_code: "CODE-1".into(),
            expires_at: "1970-01-01T01:00:00Z".parse().expect("timestamp"),
            server_key_id: fixture.server_key_id.clone(),
            server_public_key_spki_b64: fixture.server_spki.clone(),
        }
    }

    fn other_tenant() -> TenantId {
        TenantId::parse("tnt_01ARZ3NDEKTSV4RRFFQ69G5FAW").expect("tenant id")
    }

    fn completed(fixture: &Fixture) -> EnrollmentCompleteResponse {
        completed_for(fixture, tenant())
    }

    fn completed_for(fixture: &Fixture, tenant_id: TenantId) -> EnrollmentCompleteResponse {
        EnrollmentCompleteResponse {
            device_id: DeviceId::from_label("dev_1"),
            tenant_id,
            mode: ManagementMode::DeviceOwner,
            server_url: "https://mdm.example".into(),
            server_key_id: fixture.server_key_id.clone(),
            server_public_key_spki_b64: fixture.server_spki.clone(),
            enrolled_at: "1970-01-01T00:01:00Z".parse().expect("timestamp"),
        }
    }

    /// Signs what the machine asked the device to sign, as the keystore would.
    fn sign(fixture: &Fixture, effects: &[Effect]) -> Event {
        let message = effects
            .iter()
            .find_map(|effect| match effect {
                Effect::Sign { message, .. } => Some(message.clone()),
                _ => None,
            })
            .expect("a sign effect");
        let signature: Signature = fixture.device.sign(&message);
        Event::Signed(Ok(signature.to_der().as_bytes().to_vec()))
    }

    /// Enrolls by the tenant URL and accepts its discovery. Returns the effects
    /// of the discovery step, which generate the device key.
    fn enroll_discovered(world: &mut World, fixture: &Fixture) -> Vec<Effect> {
        world
            .step(enroll(url_request(fixture, None)))
            .expect("enroll");
        world
            .step(Event::Discovered(Ok(url_discovery(
                fixture,
                vec![ManagementMode::DeviceOwner],
            ))))
            .expect("discovered")
    }

    /// Runs a tenant URL enrollment up to the approval.
    fn await_approval(world: &mut World, fixture: &Fixture) {
        let effects = enroll_discovered(world, fixture);
        assert_eq!(effects, vec![Effect::GenerateKey]);
        let effects = world.step(Event::KeyReady(Ok(key(fixture)))).expect("key");
        assert!(matches!(effects.as_slice(), [Effect::Sign { .. }]));
        let effects = world.step(sign(fixture, &effects)).expect("signed");
        let [Effect::Start { request, .. }] = effects.as_slice() else {
            panic!("expected the start request, got {effects:?}");
        };
        assert_eq!(request.tenant, Some(tenant()));
        assert!(request.email.is_none());
        let effects = world
            .step(Event::Started(Ok(started(fixture))))
            .expect("started");
        assert!(effects.is_empty());
        assert!(matches!(
            world.state(),
            AgentState::Enrolling(EnrollFlow::AwaitingApproval(_))
        ));
    }

    /// Delivers the callback, signs the completion, and returns the effects of
    /// the completion request.
    fn approve(world: &mut World, fixture: &Fixture) -> Vec<Effect> {
        let effects = world
            .step(Event::Callback(EnrollCallback {
                id: EnrollmentSessionId::from_label("ens_1"),
            }))
            .expect("callback");
        let effects = world
            .step(sign(fixture, &effects))
            .expect("completion signed");
        assert!(matches!(effects.as_slice(), [Effect::Complete { .. }]));
        effects
    }

    fn enrol_by_url(world: &mut World, fixture: &Fixture) {
        await_approval(world, fixture);
        approve(world, fixture);
        let effects = world
            .step(Event::Completed(Ok(completed(fixture))))
            .expect("completed");
        assert!(effects.contains(&Effect::ResetManaged));
        assert!(effects.contains(&Effect::FirstSync));
        assert!(matches!(world.state(), AgentState::Enrolled(_)));
    }

    fn abort_error(effects: &[Effect]) -> Option<&str> {
        effects.iter().find_map(|effect| match effect {
            Effect::RecordError(error) => Some(error.code.as_str()),
            _ => None,
        })
    }

    fn url_request(fixture: &Fixture, mode: Option<ManagementMode>) -> EnrollRequest {
        EnrollRequest::Url {
            server_url: server(),
            tenant: tenant(),
            key_pin: Some(fixture.pin.clone()),
            mode,
        }
    }

    fn url_discovery(fixture: &Fixture, modes: Vec<ManagementMode>) -> DiscoveryDocument {
        DiscoveryDocument {
            tenant_id: tenant(),
            tenant_name: "Acme".into(),
            domain: None,
            server_url: "https://mdm.example".into(),
            server_key_id: fixture.server_key_id.clone(),
            server_public_key_spki_b64: fixture.server_spki.clone(),
            supported_modes: modes,
            enrollment_session_url: "https://mdm.example/mdm/v1/enroll/sessions".into(),
        }
    }

    #[test]
    fn an_enrollment_url_discovers_then_starts_with_its_token_and_pin() {
        let fixture = fixture();
        let mut world = World::new();
        let effects = world
            .step(enroll(url_request(&fixture, None)))
            .expect("enroll");
        assert_eq!(
            effects,
            vec![Effect::Discover(DiscoveryQuery::Tenant {
                server_url: server(),
                tenant: tenant(),
            })]
        );
        let effects = world
            .step(Event::Discovered(Ok(url_discovery(
                &fixture,
                vec![ManagementMode::DeviceOwner],
            ))))
            .expect("discovered");
        assert_eq!(effects, vec![Effect::GenerateKey]);
        let AgentState::Enrolling(EnrollFlow::GeneratingKey(plan)) = world.state() else {
            panic!("expected key generation, got {:?}", world.state());
        };
        assert_eq!(plan.identity, Identity::Tenant(tenant()));
        assert_eq!(plan.key_pin.as_deref(), Some(fixture.pin.as_str()));
        assert_eq!(plan.mode, ManagementMode::DeviceOwner);
        let effects = world.step(Event::KeyReady(Ok(key(&fixture)))).expect("key");
        let effects = world.step(sign(&fixture, &effects)).expect("signed");
        let [Effect::Start { url, request }] = effects.as_slice() else {
            panic!("expected the start request, got {effects:?}");
        };
        assert_eq!(url, "https://mdm.example/mdm/v1/enroll/sessions");
        assert_eq!(request.tenant, Some(tenant()));
        world
            .step(Event::Started(Ok(started(&fixture))))
            .expect("started");
        assert!(matches!(
            world.state(),
            AgentState::Enrolling(EnrollFlow::AwaitingApproval(_))
        ));
    }

    #[test]
    fn an_enrollment_url_stops_when_discovery_disagrees_with_the_link() {
        let fixture = fixture();
        let other = self::fixture();
        let moved = DiscoveryDocument {
            server_url: "https://other.example".into(),
            enrollment_session_url: "https://other.example/mdm/v1/enroll/sessions".into(),
            ..url_discovery(&fixture, vec![ManagementMode::DeviceOwner])
        };
        for (mode, discovery, expected) in [
            (None, moved, "server_mismatch"),
            (
                None,
                url_discovery(&other, vec![ManagementMode::DeviceOwner]),
                "key_pin_mismatch",
            ),
            (
                Some(ManagementMode::WorkProfile),
                url_discovery(&fixture, vec![ManagementMode::DeviceOwner]),
                "mode_not_supported",
            ),
            (
                None,
                url_discovery(&fixture, vec![ManagementMode::WorkProfile]),
                "management_role_mismatch",
            ),
        ] {
            let mut world = World::new();
            world
                .step(enroll(url_request(&fixture, mode)))
                .expect("enroll");
            let effects = world
                .step(Event::Discovered(Ok(discovery)))
                .expect("a refusal is a step");
            assert_eq!(abort_error(&effects), Some(expected));
            assert_eq!(world.state(), &AgentState::Unenrolled);
        }
    }

    #[test]
    fn scripted_runs_reach_every_row_of_the_table() {
        let fixture = fixture();
        let mut world = World {
            state: None,
            ..World::new()
        };

        enrol_by_url(&mut world, &fixture);
        let effects = world.step(Event::Unenroll).expect("unenroll");
        assert!(effects.is_empty());
        let effects = world
            .step(Event::Unenroll)
            .expect("unenroll while unenrolling");
        assert!(effects.is_empty());
        assert!(matches!(world.state(), AgentState::Unenrolling(_)));
        let effects = world.step(Event::Wipe).expect("wipe while unenrolling");
        assert!(effects.contains(&Effect::DeleteKey {
            alias: "dev-key-1".into()
        }));
        assert_eq!(world.state(), &AgentState::Wiped);

        enrol_by_url(&mut world, &fixture);
        world.step(Event::Wipe).expect("wipe");
        assert_eq!(world.state(), &AgentState::Wiped);

        world = World {
            coverage: world.coverage,
            ..World::new()
        };
        enrol_by_url(&mut world, &fixture);
        let effects = world.step(Event::Unenroll).expect("unenroll");
        assert!(effects.is_empty());
        let effects = world.step(Event::Released).expect("released");
        assert!(effects.contains(&Effect::ResetManaged));
        assert_eq!(world.state(), &AgentState::Unenrolled);

        let discovery = DiscoveryDocument {
            tenant_id: tenant(),
            tenant_name: "Acme".into(),
            domain: Some("example.com".into()),
            server_url: "https://mdm.example".into(),
            server_key_id: fixture.server_key_id.clone(),
            server_public_key_spki_b64: fixture.server_spki.clone(),
            supported_modes: vec![ManagementMode::DeviceOwner],
            enrollment_session_url: "https://mdm.example/mdm/v1/enroll/sessions".into(),
        };
        let effects = world
            .step(enroll(EnrollRequest::Email {
                email: Email::parse("alice@example.com").expect("email"),
                mode: None,
            }))
            .expect("email enroll");
        assert_eq!(
            effects,
            vec![Effect::Discover(DiscoveryQuery::Domain(
                "example.com".into()
            ))]
        );
        let effects = world
            .step(Event::Discovered(Ok(discovery)))
            .expect("discovered");
        assert_eq!(effects, vec![Effect::GenerateKey]);
        let effects = world.step(Event::KeyReady(Ok(key(&fixture)))).expect("key");
        let effects = world.step(sign(&fixture, &effects)).expect("signed");
        let [Effect::Start { request, .. }] = effects.as_slice() else {
            panic!("expected the start request");
        };
        assert_eq!(
            request.email.as_ref().map(Email::as_str),
            Some("alice@example.com")
        );
        world
            .step(Event::Started(Ok(started(&fixture))))
            .expect("started");
        approve(&mut world, &fixture);
        world
            .step(Event::Completed(Ok(completed(&fixture))))
            .expect("completed");
        world.step(Event::Unenroll).expect("unenroll");
        world.step(Event::Released).expect("released");

        world = World {
            coverage: world.coverage,
            ..World::new()
        };
        world
            .step(enroll(EnrollRequest::Email {
                email: Email::parse("bob@example.com").expect("email"),
                mode: None,
            }))
            .expect("email enroll");
        let effects = world
            .step(Event::Discovered(Err(EngineError::new(
                "discovery_not_found",
                "missing",
            ))))
            .expect("discovery failure is a step, not a refusal");
        assert_eq!(abort_error(&effects), Some("discovery_not_found"));
        assert_eq!(world.state(), &AgentState::Unenrolled);

        world = World {
            coverage: world.coverage,
            ..World::new()
        };
        enroll_discovered(&mut world, &fixture);
        let effects = world
            .step(Event::KeyReady(Err(EngineError::new("keystore", "no key"))))
            .expect("key failure");
        assert_eq!(abort_error(&effects), Some("keystore"));
        assert_eq!(world.state(), &AgentState::Unenrolled);

        world = World {
            coverage: world.coverage,
            ..World::new()
        };
        enroll_discovered(&mut world, &fixture);
        world.step(Event::KeyReady(Ok(key(&fixture)))).expect("key");
        let effects = world
            .step(Event::Signed(Err(EngineError::new(
                "keystore_sign",
                "locked",
            ))))
            .expect("sign failure");
        assert!(effects.contains(&Effect::DeleteKey {
            alias: "dev-key-1".into()
        }));
        assert_eq!(world.state(), &AgentState::Unenrolled);

        world = World {
            coverage: world.coverage,
            ..World::new()
        };
        enroll_discovered(&mut world, &fixture);
        world.step(Event::KeyReady(Ok(key(&fixture)))).expect("key");
        world
            .step(Event::Signed(Ok(vec![0x30, 0x00])))
            .expect("signed");
        let mut mismatched = started(&fixture);
        mismatched.server_public_key_spki_b64 = fixture.device_spki.clone();
        let effects = world
            .step(Event::Started(Ok(mismatched)))
            .expect("pin failure");
        assert!(abort_error(&effects).is_some());
        assert_eq!(world.state(), &AgentState::Unenrolled);

        world = World {
            coverage: world.coverage,
            ..World::new()
        };
        await_approval(&mut world, &fixture);
        world.now = OffsetDateTime::UNIX_EPOCH + time::Duration::hours(2);
        let effects = world
            .step(Event::Callback(EnrollCallback {
                id: EnrollmentSessionId::from_label("ens_1"),
            }))
            .expect("expired callback");
        assert_eq!(abort_error(&effects), Some("enrollment_expired"));
        world.now = OffsetDateTime::UNIX_EPOCH;

        world = World {
            coverage: world.coverage,
            ..World::new()
        };
        await_approval(&mut world, &fixture);
        approve(&mut world, &fixture);
        let effects = world
            .step(Event::Completed(Err(EngineError::new(
                "tenant_mismatch",
                "bad",
            ))))
            .expect("completion failure");
        assert_eq!(abort_error(&effects), Some("tenant_mismatch"));
        assert_eq!(world.state(), &AgentState::Unenrolled);

        world = World {
            coverage: world.coverage,
            ..World::new()
        };
        await_approval(&mut world, &fixture);
        let effects = world
            .step(Event::Restarted)
            .expect("restart keeps approval");
        assert!(effects.is_empty());
        assert!(matches!(
            world.state(),
            AgentState::Enrolling(EnrollFlow::AwaitingApproval(_))
        ));
        let effects = world
            .step(Event::Callback(EnrollCallback {
                id: EnrollmentSessionId::from_label("ens_1"),
            }))
            .expect("callback after restart");
        assert!(matches!(effects.as_slice(), [Effect::Sign { .. }]));

        world = World {
            coverage: world.coverage,
            ..World::new()
        };
        enroll_discovered(&mut world, &fixture);
        let effects = world
            .step(Event::Restarted)
            .expect("restart stops the enrollment");
        assert_eq!(abort_error(&effects), Some("enrollment_interrupted"));
        assert_eq!(world.state(), &AgentState::Unenrolled);
        assert_eq!(world.state(), &AgentState::Unenrolled);

        assert_eq!(world.coverage.missing(), Vec::new(), "rows never reached");
    }

    #[test]
    fn refusals_leave_the_state_unchanged() {
        let fixture = fixture();
        let mut world = World::new();
        assert!(
            world
                .step(Event::Callback(EnrollCallback {
                    id: EnrollmentSessionId::from_label("ens_1"),
                }))
                .is_err()
        );
        assert_eq!(world.state(), &AgentState::Unenrolled);
        assert!(world.step(Event::Unenroll).is_err());
        enroll_discovered(&mut world, &fixture);
        let refused = world.step(enroll(url_request(&fixture, None)));
        assert_eq!(refused.expect_err("refused").code, "enrollment_in_progress");
        assert!(matches!(
            world.state(),
            AgentState::Enrolling(EnrollFlow::GeneratingKey(_))
        ));
    }

    #[test]
    fn a_completion_for_another_tenant_aborts_and_deletes_the_key() {
        let fixture = fixture();
        let mut world = World::new();
        await_approval(&mut world, &fixture);
        approve(&mut world, &fixture);
        let effects = world
            .step(Event::Completed(Ok(completed_for(
                &fixture,
                other_tenant(),
            ))))
            .expect("a refusal is a step");
        assert_eq!(abort_error(&effects), Some("tenant_mismatch"));
        assert!(effects.contains(&Effect::DeleteKey {
            alias: "dev-key-1".into()
        }));
        assert_eq!(world.state(), &AgentState::Unenrolled);
    }

    struct AgentSpec {
        fixture: Fixture,
        valid_der: Vec<u8>,
    }

    impl AgentSpec {
        fn new() -> Self {
            let fixture = fixture();
            let signature: Signature = fixture.device.sign(b"enrollment proof");
            Self {
                valid_der: signature.to_der().as_bytes().to_vec(),
                fixture,
            }
        }

        fn discovery(&self) -> DiscoveryDocument {
            url_discovery(&self.fixture, vec![ManagementMode::DeviceOwner])
        }

        fn failure(code: &str) -> EngineError {
            EngineError::new(code, "failed")
        }
    }

    impl Spec for AgentSpec {
        type Machine = Agent;
        type Key = String;

        fn initial(&self) -> Vec<Option<AgentState>> {
            vec![None, Some(AgentState::Unenrolled)]
        }

        fn key(&self, state: Option<&AgentState>) -> String {
            format!("{state:?}")
        }

        fn clocks(&self, state: Option<&AgentState>) -> Vec<OffsetDateTime> {
            match state {
                Some(AgentState::Enrolling(EnrollFlow::AwaitingApproval(pending))) => {
                    let expires = OffsetDateTime::UNIX_EPOCH
                        + time::Duration::milliseconds(pending.expires_at.unix_millis());
                    let just_before = expires
                        .checked_sub(time::Duration::milliseconds(1))
                        .unwrap_or(expires);
                    vec![OffsetDateTime::UNIX_EPOCH, just_before, expires]
                }
                _ => vec![OffsetDateTime::UNIX_EPOCH],
            }
        }

        fn events(&self, _state: Option<&AgentState>, _now: OffsetDateTime) -> Vec<Event> {
            let fixture = &self.fixture;
            vec![
                enroll(url_request(fixture, None)),
                Event::Enroll {
                    request: url_request(fixture, None),
                    device: device_descriptor(),
                    role: Some(ManagementMode::DeviceOwner),
                    online: false,
                },
                Event::Enroll {
                    request: url_request(fixture, None),
                    device: device_descriptor(),
                    role: None,
                    online: true,
                },
                Event::Discovered(Ok(self.discovery())),
                Event::Discovered(Err(Self::failure("discovery_failed"))),
                Event::KeyReady(Ok(key(fixture))),
                Event::KeyReady(Err(Self::failure("keystore"))),
                Event::Signed(Ok(self.valid_der.clone())),
                Event::Signed(Ok(vec![0])),
                Event::Signed(Err(Self::failure("keystore_sign"))),
                Event::Restarted,
                Event::Started(Ok(started(fixture))),
                Event::Started(Err(Self::failure("start_failed"))),
                Event::Callback(EnrollCallback {
                    id: EnrollmentSessionId::from_label("ens_1"),
                }),
                Event::Callback(EnrollCallback {
                    id: EnrollmentSessionId::from_label("ens_2"),
                }),
                Event::Completed(Ok(completed(fixture))),
                Event::Completed(Ok(completed_for(fixture, other_tenant()))),
                Event::Completed(Err(Self::failure("complete_failed"))),
                Event::Unenroll,
                Event::Released,
                Event::Wipe,
            ]
        }

        fn label(&self, event: &Event) -> String {
            format!("{event:?}")
        }

        fn answers(&self, effect: &Effect) -> Vec<Event> {
            let fixture = &self.fixture;
            match effect {
                Effect::GenerateKey => vec![
                    Event::KeyReady(Ok(key(fixture))),
                    Event::KeyReady(Err(Self::failure("keystore"))),
                ],
                Effect::Discover(_) => vec![
                    Event::Discovered(Ok(self.discovery())),
                    Event::Discovered(Err(Self::failure("discovery_failed"))),
                ],
                Effect::Sign { .. } => vec![
                    Event::Signed(Ok(self.valid_der.clone())),
                    Event::Signed(Ok(vec![0])),
                    Event::Signed(Err(Self::failure("keystore_sign"))),
                ],
                Effect::Start { .. } => vec![
                    Event::Started(Ok(started(fixture))),
                    Event::Started(Err(Self::failure("start_failed"))),
                ],
                Effect::Complete { .. } => vec![
                    Event::Completed(Ok(completed(fixture))),
                    Event::Completed(Ok(completed_for(fixture, other_tenant()))),
                    Event::Completed(Err(Self::failure("complete_failed"))),
                ],
                Effect::DeleteKey { .. }
                | Effect::RecordError(_)
                | Effect::ResetManaged
                | Effect::Schedule(_)
                | Effect::Notify(_)
                | Effect::FirstSync => Vec::new(),
            }
        }

        fn step(&self, stepped: &Stepped<'_, Agent>) -> Result<(), String> {
            if let (Some(AgentState::Enrolling(EnrollFlow::Completing(pending))), Ok(next)) =
                (stepped.from, stepped.outcome)
                && let Some(AgentState::Enrolled(enrollment)) = next.state.as_ref()
                && enrollment.tenant_id != pending.tenant_id
            {
                return Err(format!(
                    "enrolled in {} after starting in {}",
                    enrollment.tenant_id, pending.tenant_id
                ));
            }
            if matches!(stepped.event, Event::Unenroll)
                && matches!(
                    stepped.from,
                    Some(AgentState::Enrolled(_) | AgentState::Unenrolling(_))
                )
                && stepped.outcome.is_err()
            {
                return Err("unenroll refused while enrolled or unenrolling".into());
            }
            Ok(())
        }

        fn terminal(&self, state: Option<&AgentState>) -> bool {
            matches!(
                state,
                None | Some(AgentState::Unenrolled | AgentState::Wiped)
            )
        }
    }

    #[test]
    fn the_agent_is_consistent_with_its_table_and_answers() {
        let report = explore(&AgentSpec::new(), Limits::default())
            .unwrap_or_else(|violation| panic!("{violation}"));
        assert!(
            report.exhausted,
            "the search hit a limit after {} states",
            report.states
        );
        assert_eq!(report.missing, Vec::new(), "rows never reached");
    }
}
