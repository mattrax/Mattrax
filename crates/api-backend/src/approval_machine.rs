use android_dm_policy::ManagementMode;
use mttx_domain::Timestamp;
use mttx_machine::{Cx, Kind, Machine, Next, transitions};
use serde::{Deserialize, Serialize};

use crate::access::Origin;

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

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredIdentity {
    pub provider: String,
    pub subject: String,
    pub email: Option<String>,
    pub claims: serde_json::Value,
    pub origin: Origin,
    pub refresh_token: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ApprovalBase {
    pub kind: String,
    pub tenant: Option<String>,
    pub user_code: String,
    pub device_secret_sha256: Option<String>,
    pub android: Option<AndroidDevice>,
    pub started_at: Timestamp,
    pub expires_at: Timestamp,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Pending {
    pub base: ApprovalBase,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SignedIn {
    pub base: ApprovalBase,
    pub binding: String,
    pub identity: StoredIdentity,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Approved {
    pub base: ApprovalBase,
    pub binding: String,
    pub identity: StoredIdentity,
    pub device_user: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Kind)]
pub enum ApprovalState {
    Pending(Pending),
    SignedIn(SignedIn),
    Approved(Approved),
}

impl ApprovalState {
    pub fn base(&self) -> &ApprovalBase {
        match self {
            Self::Pending(value) => &value.base,
            Self::SignedIn(value) => &value.base,
            Self::Approved(value) => &value.base,
        }
    }

    pub fn pending(&self) -> Option<&Pending> {
        match self {
            Self::Pending(value) => Some(value),
            _ => None,
        }
    }

    pub fn signed_in(&self) -> Option<&SignedIn> {
        match self {
            Self::SignedIn(value) => Some(value),
            _ => None,
        }
    }

    pub fn approved(&self) -> Option<&Approved> {
        match self {
            Self::Approved(value) => Some(value),
            _ => None,
        }
    }

    pub fn signable(&self) -> bool {
        matches!(self, Self::Pending(_) | Self::SignedIn(_))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    Approve,
    Deny,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeviceUserFact {
    Allowed(Option<String>),
    Refused { code: String, detail: String },
}

#[derive(Clone, Debug, PartialEq, Kind)]
pub enum Event {
    Start {
        kind: String,
        tenant: Option<String>,
        device_secret_sha256: Option<String>,
        android: Option<AndroidDevice>,
        ttl_seconds: i64,
    },
    SignIn {
        binding: String,
        identity: StoredIdentity,
    },
    Decide {
        binding: Option<String>,
        decision: Decision,
        typed_code: String,
        device_user: DeviceUserFact,
    },
    Take {
        device_secret_sha256: Option<String>,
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
    Forbidden { code: String, detail: String },
    Pending,
    InvalidGrant,
}

pub struct Approval;

transitions! {
    Approval {
        _ : Start => Pending,
        Pending : SignIn => SignedIn,
        SignedIn : SignIn => SignedIn,
        SignedIn : Decide => Approved,
        SignedIn : Decide => _,
        Approved : Take => _,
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
            (
                None,
                Event::Start {
                    kind,
                    tenant,
                    device_secret_sha256,
                    android,
                    ttl_seconds,
                },
            ) => ApprovalState::Pending(Pending {
                base: ApprovalBase {
                    kind,
                    tenant,
                    user_code: random_code(cx),
                    device_secret_sha256,
                    android,
                    started_at: now,
                    expires_at: now.add_seconds(ttl_seconds),
                },
            }),
            (Some(ApprovalState::Pending(pending)), Event::SignIn { binding, identity }) => {
                ApprovalState::SignedIn(SignedIn {
                    base: pending.base.clone(),
                    binding,
                    identity,
                })
            }
            (Some(ApprovalState::SignedIn(signed)), Event::SignIn { binding, identity }) => {
                ApprovalState::SignedIn(SignedIn {
                    base: signed.base.clone(),
                    binding,
                    identity,
                })
            }
            (None, _) => return Err(Error::NotFound),
            (Some(ApprovalState::Approved(_)), Event::SignIn { .. }) => {
                return Err(Error::Finished);
            }
            (Some(ApprovalState::Approved(_)), Event::Decide { .. }) => {
                return Err(Error::Finished);
            }
            (Some(ApprovalState::Pending(_)), Event::Decide { binding, .. }) => {
                let _ = binding;
                return Err(Error::NotSignedIn);
            }
            (
                Some(ApprovalState::SignedIn(signed)),
                Event::Decide {
                    binding,
                    decision,
                    typed_code,
                    device_user,
                },
            ) => {
                let binding = binding.ok_or(Error::Binding)?;
                if signed.binding != binding {
                    return Err(Error::Binding);
                }
                if decision == Decision::Deny
                    || normalize_code(&typed_code) != signed.base.user_code
                {
                    return Ok(Next::new(None, Vec::new()));
                }
                let device_user = match device_user {
                    DeviceUserFact::Allowed(device_user) => device_user,
                    DeviceUserFact::Refused { code, detail } => {
                        return Err(Error::Forbidden { code, detail });
                    }
                };
                ApprovalState::Approved(Approved {
                    base: signed.base.clone(),
                    binding: signed.binding.clone(),
                    identity: signed.identity.clone(),
                    device_user,
                })
            }
            (
                Some(state),
                Event::Take {
                    device_secret_sha256,
                },
            ) => {
                if state.base().device_secret_sha256 != device_secret_sha256 {
                    return Err(Error::InvalidGrant);
                }
                return match state {
                    ApprovalState::Pending(_) | ApprovalState::SignedIn(_) => Err(Error::Pending),
                    ApprovalState::Approved(_) => Ok(Next::new(None, Vec::new())),
                };
            }
            (Some(_), Event::Start { .. }) => return Err(Error::Finished),
        };
        Ok(Next::new(Some(next), Vec::new()))
    }
}

#[cfg(test)]
mod tests {
    use mttx_machine::check::{Limits, Spec, Stepped, explore};
    use mttx_machine::{Coverage, Cx, run};
    use time::{Duration, OffsetDateTime};

    use super::*;

    struct Fixed;

    impl mttx_machine::Entropy for Fixed {
        fn fill_bytes(&self, dst: &mut [u8]) {
            dst.fill(3);
        }
    }

    static FIXED: Fixed = Fixed;

    fn cx() -> Cx<'static> {
        Cx {
            now: OffsetDateTime::UNIX_EPOCH + Duration::seconds(100),
            entropy: &FIXED,
        }
    }

    fn start() -> Event {
        Event::Start {
            kind: "cli".to_owned(),
            tenant: None,
            device_secret_sha256: Some("secret".to_owned()),
            android: None,
            ttl_seconds: 600,
        }
    }

    fn sign_in() -> Event {
        Event::SignIn {
            binding: "binding".to_owned(),
            identity: StoredIdentity {
                provider: "mattrax".to_owned(),
                subject: "ada".to_owned(),
                email: None,
                claims: serde_json::json!({}),
                origin: Origin::Mattrax,
                refresh_token: None,
            },
        }
    }

    #[test]
    fn approval_transitions_cover_every_table_row() {
        let cx = cx();
        let mut coverage = Coverage::new::<Approval>();
        let started = run::<Approval>(None, start(), &cx).expect("start");
        coverage.record(&started).expect("start row");
        let signed = run::<Approval>(started.to(), sign_in(), &cx).expect("sign in");
        coverage.record(&signed).expect("sign in row");
        let signed_again = run::<Approval>(signed.to(), sign_in(), &cx).expect("sign in again");
        coverage.record(&signed_again).expect("sign in again row");
        let code = signed_again.to().expect("state").base().user_code.clone();
        let approved = run::<Approval>(
            signed_again.to(),
            Event::Decide {
                binding: Some("binding".to_owned()),
                decision: Decision::Approve,
                typed_code: code.clone(),
                device_user: DeviceUserFact::Allowed(Some("self".to_owned())),
            },
            &cx,
        )
        .expect("approve");
        coverage.record(&approved).expect("approve row");
        assert!(matches!(approved.to(), Some(ApprovalState::Approved(_))));
        let taken = run::<Approval>(
            approved.to(),
            Event::Take {
                device_secret_sha256: Some("secret".to_owned()),
            },
            &cx,
        )
        .expect("take");
        coverage.record(&taken).expect("take row");
        assert_eq!(taken.to(), None);

        let pending = run::<Approval>(None, start(), &cx).expect("start");
        let refused = run::<Approval>(
            pending.to(),
            Event::Decide {
                binding: None,
                decision: Decision::Deny,
                typed_code: String::new(),
                device_user: DeviceUserFact::Allowed(None),
            },
            &cx,
        );
        assert!(refused.is_err());
        let signed = run::<Approval>(pending.to(), sign_in(), &cx).expect("sign in");
        let wrong = run::<Approval>(
            signed.to(),
            Event::Decide {
                binding: Some("binding".to_owned()),
                decision: Decision::Approve,
                typed_code: "WRONG".to_owned(),
                device_user: DeviceUserFact::Allowed(None),
            },
            &cx,
        )
        .expect("wrong code denies");
        coverage.record(&wrong).expect("deny row");
        assert_eq!(wrong.to(), None);
        let signed = run::<Approval>(pending.to(), sign_in(), &cx).expect("sign in");
        let deny = run::<Approval>(
            signed.to(),
            Event::Decide {
                binding: Some("binding".to_owned()),
                decision: Decision::Deny,
                typed_code: code,
                device_user: DeviceUserFact::Allowed(None),
            },
            &cx,
        )
        .expect("deny");
        coverage.record(&deny).expect("deny row");
        assert_eq!(deny.to(), None);
        assert_eq!(coverage.missing(), Vec::new());
    }

    fn approval_identity(subject: &str) -> StoredIdentity {
        StoredIdentity {
            provider: "mattrax".to_owned(),
            subject: subject.to_owned(),
            email: None,
            claims: serde_json::json!({}),
            origin: Origin::Mattrax,
            refresh_token: None,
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
            let mut events = Vec::new();
            for device_secret_sha256 in [Some("s".to_owned()), None] {
                events.push(Event::Start {
                    kind: "cli".to_owned(),
                    tenant: None,
                    device_secret_sha256,
                    android: None,
                    ttl_seconds: 600,
                });
            }
            for binding in ["b1", "b2"] {
                for subject in ["ada", "grace"] {
                    events.push(Event::SignIn {
                        binding: binding.to_owned(),
                        identity: approval_identity(subject),
                    });
                }
            }
            for binding in [Some("b1".to_owned()), Some("b2".to_owned()), None] {
                for decision in [Decision::Approve, Decision::Deny] {
                    for typed_code in &codes {
                        for device_user in [
                            DeviceUserFact::Allowed(None),
                            DeviceUserFact::Refused {
                                code: "forbidden".to_owned(),
                                detail: "no".to_owned(),
                            },
                        ] {
                            events.push(Event::Decide {
                                binding: binding.clone(),
                                decision,
                                typed_code: typed_code.clone(),
                                device_user,
                            });
                        }
                    }
                }
            }
            for device_secret_sha256 in [Some("s".to_owned()), None] {
                events.push(Event::Take {
                    device_secret_sha256,
                });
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
            let code = &state.base().user_code;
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
                    Some(ApprovalState::SignedIn(signed)),
                    Event::Decide { binding, .. },
                    Some(ApprovalState::Approved(approved)),
                ) => {
                    if binding.as_deref() != Some(signed.binding.as_str()) {
                        Err(format!(
                            "approved under binding {binding:?}, signed in as {}",
                            signed.binding
                        ))
                    } else if approved.identity != signed.identity {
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
                    Some(ApprovalState::Approved(approved))
                        if approved.base.device_secret_sha256 == *device_secret_sha256 =>
                    {
                        Ok(())
                    }
                    _ => Err(format!(
                        "a take of {device_secret_sha256:?} finished {from:?}"
                    )),
                },
                _ => Ok(()),
            }
        }

        fn terminal(&self, state: Option<&ApprovalState>) -> bool {
            state.is_none()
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
