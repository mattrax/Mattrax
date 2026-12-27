use android_dm_policy::ManagementMode;
use mttx_api::DeviceOwnership;
use mttx_domain::{TenantId, Timestamp};
use mttx_machine::{Cx, Kind, Machine, Next, transitions};
use serde::{Deserialize, Serialize};

use crate::sessions::SignIn;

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

/// What an approval is for. A CLI approval is taken with the device secret it started with; an Android approval is granted to the device key it was started for.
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
pub struct ApprovalBase {
    pub subject: Subject,
    pub user_code: String,
    pub started_at: Timestamp,
    pub expires_at: Timestamp,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Kind)]
pub enum ApprovalState {
    Pending {
        base: ApprovalBase,
    },
    SignedIn {
        base: ApprovalBase,
        binding: String,
        sign_in: SignIn,
    },
    Approved {
        base: ApprovalBase,
        sign_in: SignIn,
        ownership: Option<DeviceOwnership>,
    },
    Denied {
        base: ApprovalBase,
    },
}

impl ApprovalState {
    pub fn base(&self) -> &ApprovalBase {
        match self {
            Self::Pending { base }
            | Self::SignedIn { base, .. }
            | Self::Approved { base, .. }
            | Self::Denied { base } => base,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    Approve,
    Deny,
}

/// Why an approver may not approve: a stable code and a message for the page.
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

pub struct Approval;

transitions! {
    Approval {
        _ : Start => Pending,
        Pending : SignIn => SignedIn,
        SignedIn : SignIn => SignedIn,
        SignedIn : Decide => Approved,
        SignedIn : Decide => Denied,
        Approved : Take => _,
        Approved : Grant => Approved,
    }
}

impl Machine for Approval {
    type State = ApprovalState;
    type Event = Event;
    type Effect = Effect;
    type Error = Error;

    fn step(state: Option<&ApprovalState>, event: Event, cx: &Cx<'_>) -> Result<Next<Self>, Error> {
        let now = Timestamp::from_offset_date_time(cx.now);
        let next = match (state, event) {
            (None, Event::Start { subject }) => {
                let expires_at = now.add_seconds(subject.ttl_seconds());
                ApprovalState::Pending {
                    base: ApprovalBase {
                        subject,
                        user_code: random_code(cx),
                        started_at: now,
                        expires_at,
                    },
                }
            }
            (None, _) => return Err(Error::NotFound),
            (
                Some(ApprovalState::Pending { base } | ApprovalState::SignedIn { base, .. }),
                Event::SignIn { binding, sign_in },
            ) => ApprovalState::SignedIn {
                base: base.clone(),
                binding,
                sign_in,
            },
            (
                Some(ApprovalState::Approved { .. } | ApprovalState::Denied { .. }),
                Event::SignIn { .. } | Event::Decide { .. },
            ) => {
                return Err(Error::Finished);
            }
            (Some(ApprovalState::Pending { .. }), Event::Decide { .. }) => {
                return Err(Error::NotSignedIn);
            }
            (
                Some(ApprovalState::SignedIn {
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
                        Some(ApprovalState::Denied { base: base.clone() }),
                        Vec::new(),
                    ));
                }
                ApprovalState::Approved {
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
                    ApprovalState::Approved { .. } => Ok(Next::new(None, Vec::new())),
                    ApprovalState::Denied { .. } => Err(Error::Denied),
                    ApprovalState::Pending { .. } | ApprovalState::SignedIn { .. } => {
                        Err(Error::Pending)
                    }
                };
            }
            (Some(state), Event::Grant { tenant, device_key }) => {
                let ApprovalState::Approved { base, .. } = state else {
                    return Err(match state {
                        ApprovalState::Denied { .. } => Error::Finished,
                        _ => Error::Pending,
                    });
                };
                let Subject::Android {
                    tenant: approval_tenant,
                    device,
                } = &base.subject
                else {
                    return Err(Error::InvalidGrant);
                };
                if approval_tenant.as_str() != tenant {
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
    use crate::access::Origin;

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

    struct ApprovalSpec;

    impl Spec for ApprovalSpec {
        type Machine = Approval;
        type Key = String;

        fn key(&self, state: Option<&ApprovalState>) -> String {
            format!("{state:?}")
        }

        fn events(&self, state: Option<&ApprovalState>, _now: OffsetDateTime) -> Vec<Event> {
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
                for decision in [Decision::Approve, Decision::Deny] {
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

        fn invariant(&self, state: Option<&ApprovalState>) -> Result<(), String> {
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

        fn step(&self, stepped: &Stepped<'_, Approval>) -> Result<(), String> {
            let Ok(next) = stepped.outcome else {
                return Ok(());
            };
            match (stepped.from, stepped.event, next.state.as_ref()) {
                (
                    Some(ApprovalState::SignedIn {
                        binding, sign_in, ..
                    }),
                    Event::Decide {
                        binding: decided, ..
                    },
                    Some(ApprovalState::Approved {
                        sign_in: approved_sign_in,
                        ..
                    }),
                ) => {
                    if decided.as_deref() != Some(binding.as_str()) {
                        Err(format!(
                            "approved under binding {decided:?}, signed in as {binding}"
                        ))
                    } else if approved_sign_in != sign_in {
                        Err("the approval changed the identity it was signed in with".to_owned())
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
                    Some(ApprovalState::Approved { base, .. })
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
                    let ApprovalState::Approved { base, .. } = from else {
                        return Err(format!("a grant finished {from:?}"));
                    };
                    let grant_matches = matches!(
                        &base.subject,
                        Subject::Android { tenant: approval_tenant, device }
                            if approval_tenant.as_str() == tenant
                                && device.device_public_key_spki == *device_key
                    );
                    if !grant_matches {
                        Err(format!(
                            "a grant for {tenant}/{device_key} finished {from:?}"
                        ))
                    } else if to != from {
                        Err("a grant changed the approval".to_owned())
                    } else {
                        Ok(())
                    }
                }
                _ => Ok(()),
            }
        }

        fn terminal(&self, state: Option<&ApprovalState>) -> bool {
            match state {
                None | Some(ApprovalState::Denied { .. }) => true,
                Some(ApprovalState::Approved { base, .. }) => {
                    matches!(base.subject, Subject::Android { .. })
                }
                Some(_) => false,
            }
        }
    }

    #[test]
    fn approval_is_explored_without_violation_and_covers_its_table() {
        let report = explore(&ApprovalSpec, Limits::default())
            .unwrap_or_else(|violation| panic!("{violation}"));
        assert!(report.exhausted);
        assert_eq!(report.missing, Vec::new());
    }
}
