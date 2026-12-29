use android_dm_policy::ManagementMode;
use mttx_api::DeviceOwnership;
use mttx_domain::audit::{AuditData, HandoffKind};
use mttx_domain::{TenantId, Timestamp};
use mttx_machine::{Cx, Kind, Machine, Next, transitions};
use serde::{Deserialize, Serialize};

use crate::identity::sign_in::SignIn;

pub const CLI_TTL_SECONDS: i64 = 600;
pub const ANDROID_TTL_SECONDS: i64 = 900;

const CODE_ALPHABET: &[u8] = b"BCDFGHJKLMNPQRSTVWXZ";

fn random_code(cx: &Cx<'_>) -> String {
    let mut bytes = [0u8; 8];
    cx.entropy.fill_bytes(&mut bytes);
    bytes
        .iter()
        .map(|byte| char::from(CODE_ALPHABET[usize::from(*byte) % CODE_ALPHABET.len()]))
        .collect()
}

pub fn normalize_code(value: &str) -> String {
    value
        .chars()
        .filter(|character| character.is_ascii_alphanumeric())
        .map(|character| character.to_ascii_uppercase())
        .collect()
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AndroidDevice {
    pub device_public_key_spki: String,
    pub model: String,
    pub os: String,
    pub mode: ManagementMode,
}

/// What a handoff is for. A CLI handoff is taken with the device secret it started with; an Android handoff is granted to the device key it was started for.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Subject {
    Cli {
        device_secret_sha256: String,
        tenant: Option<TenantId>,
    },
    Android {
        tenant: TenantId,
        device: AndroidDevice,
    },
}

impl Subject {
    pub fn ttl_seconds(&self) -> i64 {
        match self {
            Self::Cli { .. } => CLI_TTL_SECONDS,
            Self::Android { .. } => ANDROID_TTL_SECONDS,
        }
    }

    pub fn tenant(&self) -> Option<&TenantId> {
        match self {
            Self::Cli { tenant, .. } => tenant.as_ref(),
            Self::Android { tenant, .. } => Some(tenant),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HandoffBase {
    pub subject: Subject,
    pub user_code: String,
    pub started_at: Timestamp,
    pub expires_at: Timestamp,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Kind)]
pub enum HandoffState {
    Pending {
        base: HandoffBase,
    },
    SignedIn {
        base: HandoffBase,
        binding: String,
        sign_in: SignIn,
    },
    Confirmed {
        base: HandoffBase,
        sign_in: SignIn,
        ownership: Option<DeviceOwnership>,
    },
    Denied {
        base: HandoffBase,
    },
}

impl HandoffState {
    pub fn base(&self) -> &HandoffBase {
        match self {
            Self::Pending { base }
            | Self::SignedIn { base, .. }
            | Self::Confirmed { base, .. }
            | Self::Denied { base } => base,
        }
    }
}

/// A decision a browser made on a handoff, for the audit log: the handoff's tenant, the
/// sign-in that decided it, and what the event says.
pub struct Decided {
    pub tenant: Option<TenantId>,
    pub sign_in: SignIn,
    pub data: AuditData,
}

/// The decision a transition made on a signed-in handoff, or `None` when it decided nothing.
pub fn decided(from: &HandoffState, to: Option<&HandoffState>) -> Option<Decided> {
    let HandoffState::SignedIn { base, sign_in, .. } = from else {
        return None;
    };
    let handoff = match base.subject {
        Subject::Cli { .. } => HandoffKind::Cli,
        Subject::Android { .. } => HandoffKind::Android,
    };
    let data = match to? {
        HandoffState::Confirmed { .. } => AuditData::HandoffConfirmed { handoff },
        HandoffState::Denied { .. } => AuditData::HandoffDenied { handoff },
        HandoffState::Pending { .. } | HandoffState::SignedIn { .. } => return None,
    };
    Some(Decided {
        tenant: base.subject.tenant().cloned(),
        sign_in: sign_in.clone(),
        data,
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    Confirm,
    Deny,
}

/// Why the handoff can't be confirmed: a stable code and a message for the page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refusal {
    pub code: &'static str,
    pub detail: &'static str,
}

#[derive(Clone, Debug, PartialEq, Kind)]
pub enum Event {
    Start {
        subject: Subject,
    },
    SignIn {
        binding: String,
        sign_in: SignIn,
    },
    Decide {
        binding: Option<String>,
        decision: Decision,
        typed_code: String,
        ownership: Result<Option<DeviceOwnership>, Refusal>,
    },
    Take {
        device_secret_sha256: String,
    },
    Grant {
        tenant: String,
        device_key: String,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Effect {}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    NotFound,
    Finished,
    Binding,
    NotSignedIn,
    Forbidden(Refusal),
    Pending,
    Denied,
    InvalidGrant,
    WrongTenant,
    WrongKey,
}

pub struct Handoff;

transitions! {
    Handoff {
        _ : Start => Pending,
        Pending : SignIn => SignedIn,
        SignedIn : SignIn => SignedIn,
        SignedIn : Decide => Confirmed,
        SignedIn : Decide => Denied,
        Confirmed : Take => _,
        Confirmed : Grant => Confirmed,
    }
}

impl Machine for Handoff {
    type State = HandoffState;
    type Event = Event;
    type Effect = Effect;
    type Error = Error;

    fn step(state: Option<&HandoffState>, event: Event, cx: &Cx<'_>) -> Result<Next<Self>, Error> {
        let now = Timestamp::from_offset_date_time(cx.now);
        let next = match (state, event) {
            (None, Event::Start { subject }) => {
                let expires_at = now.add_seconds(subject.ttl_seconds());
                HandoffState::Pending {
                    base: HandoffBase {
                        subject,
                        user_code: random_code(cx),
                        started_at: now,
                        expires_at,
                    },
                }
            }
            (None, _) => return Err(Error::NotFound),
            (
                Some(HandoffState::Pending { base } | HandoffState::SignedIn { base, .. }),
                Event::SignIn { binding, sign_in },
            ) => HandoffState::SignedIn {
                base: base.clone(),
                binding,
                sign_in,
            },
            (
                Some(HandoffState::Confirmed { .. } | HandoffState::Denied { .. }),
                Event::SignIn { .. } | Event::Decide { .. },
            ) => {
                return Err(Error::Finished);
            }
            (Some(HandoffState::Pending { .. }), Event::Decide { .. }) => {
                return Err(Error::NotSignedIn);
            }
            (
                Some(HandoffState::SignedIn {
                    base,
                    binding: expected,
                    sign_in,
                }),
                Event::Decide {
                    binding,
                    decision,
                    typed_code,
                    ownership,
                },
            ) => {
                let binding = binding.ok_or(Error::Binding)?;
                if *expected != binding {
                    return Err(Error::Binding);
                }
                if decision == Decision::Deny || normalize_code(&typed_code) != base.user_code {
                    return Ok(Next::new(
                        Some(HandoffState::Denied { base: base.clone() }),
                        Vec::new(),
                    ));
                }
                HandoffState::Confirmed {
                    base: base.clone(),
                    sign_in: sign_in.clone(),
                    ownership: ownership.map_err(Error::Forbidden)?,
                }
            }
            (
                Some(state),
                Event::Take {
                    device_secret_sha256,
                },
            ) => {
                let Subject::Cli {
                    device_secret_sha256: expected,
                    ..
                } = &state.base().subject
                else {
                    return Err(Error::InvalidGrant);
                };
                if *expected != device_secret_sha256 {
                    return Err(Error::InvalidGrant);
                }
                return match state {
                    HandoffState::Confirmed { .. } => Ok(Next::new(None, Vec::new())),
                    HandoffState::Denied { .. } => Err(Error::Denied),
                    HandoffState::Pending { .. } | HandoffState::SignedIn { .. } => {
                        Err(Error::Pending)
                    }
                };
            }
            (Some(state), Event::Grant { tenant, device_key }) => {
                let HandoffState::Confirmed { base, .. } = state else {
                    return Err(match state {
                        HandoffState::Denied { .. } => Error::Finished,
                        _ => Error::Pending,
                    });
                };
                let Subject::Android {
                    tenant: handoff_tenant,
                    device,
                } = &base.subject
                else {
                    return Err(Error::InvalidGrant);
                };
                if handoff_tenant.as_str() != tenant {
                    return Err(Error::WrongTenant);
                }
                if device.device_public_key_spki != device_key {
                    return Err(Error::WrongKey);
                }
                return Ok(Next::new(Some(state.clone()), Vec::new()));
            }
            (Some(_), Event::Start { .. }) => return Err(Error::Finished),
        };
        Ok(Next::new(Some(next), Vec::new()))
    }
}

#[cfg(test)]
mod tests {
    use mttx_api::access::Identity;
    use mttx_domain::TenantId;
    use mttx_machine::check::{Limits, Spec, Stepped, explore};
    use time::OffsetDateTime;

    use super::*;
    use crate::identity::sign_in::Origin;

    fn tenant(value: &str) -> TenantId {
        TenantId::parse(value).expect("a tenant ID")
    }

    fn android_device(key: &str) -> AndroidDevice {
        AndroidDevice {
            device_public_key_spki: key.to_owned(),
            model: "m".to_owned(),
            os: "o".to_owned(),
            mode: ManagementMode::DeviceOwner,
        }
    }

    fn sign_in_as(subject: &str) -> SignIn {
        SignIn {
            identity: Identity {
                actor: mttx_domain::Actor {
                    provider: "mattrax".to_owned(),
                    subject: subject.to_owned(),
                    email: None,
                },
                claims: Default::default(),
            },
            origin: Origin::Mattrax,
            idp_refresh_token: None,
        }
    }

    struct HandoffSpec;

    impl Spec for HandoffSpec {
        type Machine = Handoff;
        type Key = String;

        fn key(&self, state: Option<&HandoffState>) -> String {
            format!("{state:?}")
        }

        fn events(&self, state: Option<&HandoffState>, _now: OffsetDateTime) -> Vec<Event> {
            let mut codes = vec!["WRONG".to_owned()];
            codes.extend(state.map(|state| state.base().user_code.clone()));
            let mut events = vec![
                Event::Start {
                    subject: Subject::Cli {
                        device_secret_sha256: "s".to_owned(),
                        tenant: None,
                    },
                },
                Event::Start {
                    subject: Subject::Android {
                        tenant: tenant("tnt_01HZ000000000000000000000A"),
                        device: android_device("k"),
                    },
                },
            ];
            for binding in ["b1", "b2"] {
                for subject in ["ada", "grace"] {
                    events.push(Event::SignIn {
                        binding: binding.to_owned(),
                        sign_in: sign_in_as(subject),
                    });
                }
            }
            for binding in [Some("b1".to_owned()), Some("b2".to_owned()), None] {
                for decision in [Decision::Confirm, Decision::Deny] {
                    for typed_code in &codes {
                        for ownership in [
                            Ok(None),
                            Ok(Some(DeviceOwnership::Shared)),
                            Err(Refusal {
                                code: "forbidden",
                                detail: "no",
                            }),
                        ] {
                            events.push(Event::Decide {
                                binding: binding.clone(),
                                decision,
                                typed_code: typed_code.clone(),
                                ownership,
                            });
                        }
                    }
                }
            }
            for device_secret_sha256 in ["s", "x"] {
                events.push(Event::Take {
                    device_secret_sha256: device_secret_sha256.to_owned(),
                });
            }
            for tenant in [
                "tnt_01HZ000000000000000000000A",
                "tnt_01HZ000000000000000000000B",
            ] {
                for device_key in ["k", "j"] {
                    events.push(Event::Grant {
                        tenant: tenant.to_owned(),
                        device_key: device_key.to_owned(),
                    });
                }
            }
            events
        }

        fn label(&self, event: &Event) -> String {
            format!("{event:?}")
        }

        fn invariant(&self, state: Option<&HandoffState>) -> Result<(), String> {
            let Some(state) = state else {
                return Ok(());
            };
            let base = state.base();
            if base.expires_at.unix_timestamp() <= base.started_at.unix_timestamp() {
                return Err("expires_at not after started_at".to_owned());
            }
            let code = &base.user_code;
            if code.len() == 8 && code.bytes().all(|byte| CODE_ALPHABET.contains(&byte)) {
                Ok(())
            } else {
                Err(format!("user code {code:?} is not eight code characters"))
            }
        }

        fn step(&self, stepped: &Stepped<'_, Handoff>) -> Result<(), String> {
            let Ok(next) = stepped.outcome else {
                return Ok(());
            };
            match (stepped.from, stepped.event, next.state.as_ref()) {
                (
                    Some(HandoffState::SignedIn {
                        binding, sign_in, ..
                    }),
                    Event::Decide {
                        binding: decided, ..
                    },
                    Some(HandoffState::Confirmed {
                        sign_in: confirmed_sign_in,
                        ..
                    }),
                ) => {
                    if decided.as_deref() != Some(binding.as_str()) {
                        Err(format!(
                            "confirmed under binding {decided:?}, signed in as {binding}"
                        ))
                    } else if confirmed_sign_in != sign_in {
                        Err("the handoff changed the identity it was signed in with".to_owned())
                    } else {
                        Ok(())
                    }
                }
                (
                    from,
                    Event::Take {
                        device_secret_sha256,
                    },
                    None,
                ) => match from {
                    Some(HandoffState::Confirmed { base, .. })
                        if matches!(
                            &base.subject,
                            Subject::Cli { device_secret_sha256: expected, .. }
                                if expected == device_secret_sha256
                        ) =>
                    {
                        Ok(())
                    }
                    _ => Err(format!(
                        "a take of {device_secret_sha256:?} finished {from:?}"
                    )),
                },
                (Some(from), Event::Grant { tenant, device_key }, Some(to)) => {
                    let HandoffState::Confirmed { base, .. } = from else {
                        return Err(format!("a grant finished {from:?}"));
                    };
                    let grant_matches = matches!(
                        &base.subject,
                        Subject::Android { tenant: handoff_tenant, device }
                            if handoff_tenant.as_str() == tenant
                                && device.device_public_key_spki == *device_key
                    );
                    if !grant_matches {
                        Err(format!(
                            "a grant for {tenant}/{device_key} finished {from:?}"
                        ))
                    } else if to != from {
                        Err("a grant changed the handoff".to_owned())
                    } else {
                        Ok(())
                    }
                }
                _ => Ok(()),
            }
        }

        fn terminal(&self, state: Option<&HandoffState>) -> bool {
            match state {
                None | Some(HandoffState::Denied { .. }) => true,
                Some(HandoffState::Confirmed { base, .. }) => {
                    matches!(base.subject, Subject::Android { .. })
                }
                Some(_) => false,
            }
        }
    }

    #[test]
    fn handoff_is_explored_without_violation_and_covers_its_table() {
        let report = explore(&HandoffSpec, Limits::default())
            .unwrap_or_else(|violation| panic!("{violation}"));
        assert!(report.exhausted);
        assert_eq!(report.missing, Vec::new());
    }
}
