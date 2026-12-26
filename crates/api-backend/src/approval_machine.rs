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
}

impl ApprovalState {
    pub fn base(&self) -> &ApprovalBase {
        match self {
            Self::Pending { base } | Self::SignedIn { base, .. } | Self::Approved { base, .. } => {
                base
            }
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
            (Some(ApprovalState::Approved { .. }), Event::SignIn { .. } | Event::Decide { .. }) => {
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
                    return Ok(Next::new(None, Vec::new()));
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
                    ApprovalState::Pending { .. } | ApprovalState::SignedIn { .. } => {
                        Err(Error::Pending)
                    }
                };
            }
            (Some(_), Event::Start { .. }) => return Err(Error::Finished),
        };
        Ok(Next::new(Some(next), Vec::new()))
    }
}

#[cfg(test)]
mod tests {
    use mttx_api::access::Identity;
    use mttx_machine::{Coverage, Cx, run};
    use time::{Duration, OffsetDateTime};

    use super::*;
    use crate::access::Origin;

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
            subject: Subject::Cli {
                device_secret_sha256: "secret".to_owned(),
                tenant: None,
            },
        }
    }

    fn sign_in() -> Event {
        Event::SignIn {
            binding: "binding".to_owned(),
            sign_in: SignIn {
                identity: Identity {
                    actor: mttx_domain::Actor {
                        provider: "mattrax".to_owned(),
                        subject: "ada".to_owned(),
                        email: None,
                    },
                    claims: Default::default(),
                },
                origin: Origin::Mattrax,
                idp_refresh_token: None,
            },
        }
    }

    fn decide(binding: Option<&str>, decision: Decision, typed_code: &str) -> Event {
        Event::Decide {
            binding: binding.map(str::to_owned),
            decision,
            typed_code: typed_code.to_owned(),
            ownership: Ok(None),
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
            decide(Some("binding"), Decision::Approve, &code),
            &cx,
        )
        .expect("approve");
        coverage.record(&approved).expect("approve row");
        assert!(matches!(
            approved.to(),
            Some(ApprovalState::Approved { .. })
        ));
        let taken = run::<Approval>(
            approved.to(),
            Event::Take {
                device_secret_sha256: "secret".to_owned(),
            },
            &cx,
        )
        .expect("take");
        coverage.record(&taken).expect("take row");
        assert_eq!(taken.to(), None);

        let pending = run::<Approval>(None, start(), &cx).expect("start");
        assert!(run::<Approval>(pending.to(), decide(None, Decision::Deny, ""), &cx).is_err());
        let signed = run::<Approval>(pending.to(), sign_in(), &cx).expect("sign in");
        let wrong = run::<Approval>(
            signed.to(),
            decide(Some("binding"), Decision::Approve, "WRONG"),
            &cx,
        )
        .expect("wrong code denies");
        coverage.record(&wrong).expect("deny row");
        assert_eq!(wrong.to(), None);
        let signed = run::<Approval>(pending.to(), sign_in(), &cx).expect("sign in");
        let deny = run::<Approval>(
            signed.to(),
            decide(Some("binding"), Decision::Deny, &code),
            &cx,
        )
        .expect("deny");
        coverage.record(&deny).expect("deny row");
        assert_eq!(deny.to(), None);
        assert_eq!(coverage.missing(), Vec::new());
    }
}
