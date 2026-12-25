use crate::init::{AdministratorBy, GenesisProvider};
use crate::machines::{
    Approval, Authorization, Creator, GenesisAnswer, GoneReason, Identity, Init, InitContext,
    InitEffect, InitError, InitEvent, InitState, LocalKey, Poll, Save, SignIn, SignInEffect,
    SignInEvent, SignInState, Target,
};
use mttx_api::{
    Health, HealthStatus, ServicesHealth, ServicesState, SessionInfo, TenantCreation, Version,
};
use mttx_domain::{Tenant, TenantId, Timestamp};
use mttx_machine::{Coverage, Cx, Entropy, Kind, Machine, Table, drive, run};
use std::path::PathBuf;
use time::{Duration, OffsetDateTime};

struct Fixed;
impl Entropy for Fixed {
    fn fill_bytes(&self, dst: &mut [u8]) {
        for (index, byte) in dst.iter_mut().enumerate() {
            *byte = u8::try_from((index + 7) % 256).unwrap_or(7);
        }
    }
}

fn cx_at(seconds: i64) -> Cx<'static> {
    static FIXED: Fixed = Fixed;
    Cx {
        now: OffsetDateTime::UNIX_EPOCH + Duration::seconds(seconds),
        entropy: &FIXED,
    }
}

fn step<M>(
    state: Option<&M::State>,
    event: M::Event,
    cx: &Cx<'_>,
    coverage: &mut Coverage,
) -> (Option<M::State>, Vec<M::Effect>)
where
    M: Table + Machine,
    M::State: Clone + Kind,
    M::Event: Kind,
    M::Error: std::fmt::Debug,
{
    let transition = run::<M>(state, event, cx).expect("transition is legal");
    coverage
        .record::<M>(&transition)
        .expect("transition is a table row");
    let (_, next) = transition.into_parts();
    (next.state, next.effects)
}

fn timestamp(seconds: i64) -> Timestamp {
    Timestamp::from_unix_timestamp(seconds).expect("timestamp")
}

fn tenant_id() -> TenantId {
    TenantId::parse("tnt_01J0000000000000000000000Z").expect("tenant id")
}

fn authorization(expires_in: u64) -> SignInEvent {
    SignInEvent::Authorized(Ok(Authorization {
        device_code: "secret-device-code".to_owned(),
        approval: Approval {
            user_code: "ABCD-1234".to_owned(),
            verification_uri_complete: "https://mdm.example/approve".to_owned(),
        },
        expires_in,
        interval: 1,
    }))
}

fn key_created() -> SignInEvent {
    SignInEvent::KeyCreated(Ok(crate::DpopKey::generate_with(|dst| {
        Fixed.fill_bytes(dst)
    })
    .expect("key")))
}

fn identity(target: &Target) -> Identity {
    match target {
        Target::Server { .. } => Identity::Session(SessionInfo {
            provider: "server".to_owned(),
            subject: "subject-1".to_owned(),
            email: None,
            claims_checked_at: timestamp(1),
        }),
        Target::Account => Identity::Account {
            email: Some("ada@example.com".to_owned()),
        },
    }
}

const TARGETS: [Target; 2] = [Target::Server { tenant: None }, Target::Account];

fn start_signin(target: Target, expires_in: u64, coverage: &mut Coverage) -> Option<SignInState> {
    let cx = cx_at(0);
    let server = matches!(target, Target::Server { .. });
    let (mut state, _) = step::<SignIn>(None, SignInEvent::Begin(target), &cx, coverage);
    if server {
        state = step::<SignIn>(state.as_ref(), key_created(), &cx, coverage).0;
    }
    let (state, effects) = step::<SignIn>(state.as_ref(), authorization(expires_in), &cx, coverage);
    assert!(matches!(
        effects.as_slice(),
        [SignInEffect::Announce(_), SignInEffect::PollToken { key, .. }] if key.is_some() == server
    ));
    assert!(!format!("{effects:?}").contains("secret-device-code"));
    state
}

#[test]
fn sign_in_polls_slows_down_and_saves_what_each_target_grants() {
    for target in TARGETS {
        let mut coverage = Coverage::new::<SignIn>();
        let state = start_signin(target.clone(), 600, &mut coverage);
        let (state, effects) = step::<SignIn>(
            state.as_ref(),
            SignInEvent::Polled(Err(Poll::Pending)),
            &cx_at(0),
            &mut coverage,
        );
        assert!(matches!(effects.as_slice(), [SignInEffect::Sleep(_)]));
        let (state, _) = step::<SignIn>(state.as_ref(), SignInEvent::Due, &cx_at(1), &mut coverage);
        let (state, effects) = step::<SignIn>(
            state.as_ref(),
            SignInEvent::Polled(Err(Poll::SlowDown)),
            &cx_at(1),
            &mut coverage,
        );
        assert!(
            matches!(effects.as_slice(), [SignInEffect::Sleep(slept)] if *slept == Duration::seconds(6))
        );
        assert!(run::<SignIn>(state.as_ref(), SignInEvent::Due, &cx_at(2)).is_err());
        let (state, _) = step::<SignIn>(state.as_ref(), SignInEvent::Due, &cx_at(7), &mut coverage);
        let (state, effects) = step::<SignIn>(
            state.as_ref(),
            SignInEvent::Polled(Ok("secret-token".to_owned())),
            &cx_at(7),
            &mut coverage,
        );
        assert!(matches!(
            effects.as_slice(),
            [SignInEffect::Identify { token, .. }] if token == "secret-token"
        ));
        assert!(!format!("{effects:?}").contains("secret-token"));
        let (state, effects) = step::<SignIn>(
            state.as_ref(),
            SignInEvent::Identified(Ok(identity(&target))),
            &cx_at(7),
            &mut coverage,
        );
        match (&target, effects.as_slice()) {
            (Target::Server { .. }, [SignInEffect::Save(Save::Session(credential))]) => {
                assert_eq!(credential.token, "secret-token");
            }
            (Target::Account, [SignInEffect::Save(Save::Account { token, email })]) => {
                assert_eq!(token, "secret-token");
                assert!(email.is_some());
            }
            (_, effects) => panic!("unexpected {effects:?}"),
        }
        assert!(!format!("{effects:?}").contains("secret-token"));
        let (state, _) = step::<SignIn>(
            state.as_ref(),
            SignInEvent::Saved(Ok(())),
            &cx_at(7),
            &mut coverage,
        );
        assert!(matches!(state, Some(SignInState::Saved)));
    }
}

#[test]
fn sign_in_ends_on_denial_expiry_and_its_deadline() {
    for target in TARGETS {
        for (expires_in, poll, reason) in [
            (600, Poll::Denied, GoneReason::Denied),
            (600, Poll::Expired, GoneReason::Expired),
            (0, Poll::Pending, GoneReason::TimedOut),
            (3, Poll::SlowDown, GoneReason::TimedOut),
        ] {
            let mut coverage = Coverage::new::<SignIn>();
            let state = start_signin(target.clone(), expires_in, &mut coverage);
            let (state, effects) = step::<SignIn>(
                state.as_ref(),
                SignInEvent::Polled(Err(poll)),
                &cx_at(0),
                &mut coverage,
            );
            assert!(matches!(state, Some(SignInState::Gone)));
            assert!(matches!(effects.as_slice(), [SignInEffect::Abort(gone)] if *gone == reason));
        }
    }
}

fn sign_in_event(byte: u8) -> SignInEvent {
    match byte % 9 {
        0 => SignInEvent::Begin(TARGETS[usize::from(byte >> 7)].clone()),
        1 => key_created(),
        2 => authorization(u64::from(byte >> 4)),
        3 => SignInEvent::Polled(Ok("token".to_owned())),
        4 => SignInEvent::Polled(Err(match byte >> 6 {
            0 => Poll::Pending,
            1 => Poll::SlowDown,
            2 => Poll::Denied,
            _ => Poll::Expired,
        })),
        5 => SignInEvent::Due,
        6 => SignInEvent::Identified(Ok(identity(&TARGETS[usize::from(byte >> 7)]))),
        7 => SignInEvent::Saved(Ok(())),
        _ => SignInEvent::Identified(Err("down".to_owned())),
    }
}

#[tear_pbt::test]
fn every_accepted_sign_in_transition_is_a_table_row(bytes: Vec<u8>, seconds: Vec<u8>) {
    let mut coverage = Coverage::new::<SignIn>();
    let mut state = None;
    for (index, byte) in bytes.into_iter().enumerate() {
        let elapsed = seconds.get(index).copied().map_or(0, i64::from);
        if let Ok(transition) = run::<SignIn>(state.as_ref(), sign_in_event(byte), &cx_at(elapsed))
        {
            coverage
                .record::<SignIn>(&transition)
                .expect("every accepted transition is a row");
            state = transition.into_parts().1.state;
        }
    }
}

const KEY_NAMES: [&str; 3] = ["laptop", "ci", "spare"];

fn init_context(name: Option<&str>, key: Option<&str>) -> InitContext {
    InitContext {
        config_path: PathBuf::from("/repo/mattrax.yaml"),
        server: "https://mdm.example".to_owned(),
        name: name.map(str::to_owned),
        key: key.map(str::to_owned),
    }
}

fn local_keys(count: usize) -> Vec<LocalKey> {
    KEY_NAMES
        .iter()
        .take(count)
        .map(|name| LocalKey {
            name: (*name).to_owned(),
            id: format!("id-{name}"),
        })
        .collect()
}

fn health(services: bool) -> Health {
    Health {
        version: Version {
            major: 1,
            minor: 0,
            patch: 0,
        },
        storage: HealthStatus::Ok,
        depot: HealthStatus::Ok,
        services: ServicesHealth {
            state: if services {
                ServicesState::Connected
            } else {
                ServicesState::Off
            },
            key_id: services.then(|| "sha256:00".to_owned()),
        },
        tenant_creation: TenantCreation {
            services,
            any_account: services,
            keys: Vec::new(),
        },
    }
}

fn inspected(keys: usize, account: bool) -> InitEvent {
    InitEvent::Inspected {
        config_exists: false,
        keys: local_keys(keys),
        account,
    }
}

fn created() -> InitEvent {
    InitEvent::TenantCreated(Ok(mttx_api::CreateTenantResponse {
        tenant: Tenant {
            id: tenant_id(),
            name: "Acme".to_owned(),
            domain: None,
            created_at: timestamp(1),
            active_deployment: None,
            deleted_at: None,
            restore_by: None,
        },
    }))
}

fn genesis(provider: GenesisProvider, by: AdministratorBy, administrator: &str) -> InitEvent {
    InitEvent::GenesisEntered(GenesisAnswer {
        provider,
        by,
        administrator: administrator.to_owned(),
    })
}

fn oidc() -> GenesisProvider {
    GenesisProvider::Oidc {
        issuer: "https://idp.example".to_owned(),
        client_id: "mdm".to_owned(),
    }
}

fn init_after_health(
    context: InitContext,
    inspected: InitEvent,
    services: bool,
    coverage: &mut Coverage,
) -> Result<(Option<InitState>, Vec<InitEffect>), InitError> {
    let cx = cx_at(0);
    let (state, _) = step::<Init>(None, InitEvent::Begin { context }, &cx, coverage);
    let (state, _) = step::<Init>(state.as_ref(), inspected, &cx, coverage);
    let transition = run::<Init>(
        state.as_ref(),
        InitEvent::HealthChecked(Ok(health(services))),
        &cx,
    )?;
    coverage
        .record::<Init>(&transition)
        .expect("transition is a table row");
    let (_, next) = transition.into_parts();
    Ok((next.state, next.effects))
}

fn finish_init(state: Option<InitState>, coverage: &mut Coverage) {
    let cx = cx_at(0);
    let (state, effects) = step::<Init>(state.as_ref(), created(), &cx, coverage);
    assert!(matches!(
        effects.as_slice(),
        [InitEffect::SignInToTenant { .. }]
    ));
    let (state, _) = step::<Init>(state.as_ref(), InitEvent::SignedIn(Ok(())), &cx, coverage);
    let (state, effects) = step::<Init>(
        state.as_ref(),
        InitEvent::ConfigExported(Ok("tenant:\n  name: Acme\n".to_owned())),
        &cx,
        coverage,
    );
    assert!(matches!(
        effects.as_slice(),
        [InitEffect::WriteConfig { contents, .. }] if contents.contains("server: \"https://mdm.example\"")
    ));
    let (state, _) = step::<Init>(state.as_ref(), InitEvent::Written(Ok(())), &cx, coverage);
    assert!(matches!(state, Some(InitState::Done)));
}

#[test]
fn init_with_a_creator_key_creates_the_genesis_it_is_given() {
    let mut coverage = Coverage::new::<Init>();
    let cx = cx_at(0);
    let (state, _) = step::<Init>(
        None,
        InitEvent::Begin {
            context: init_context(None, None),
        },
        &cx,
        &mut coverage,
    );
    let exists = run::<Init>(
        state.as_ref(),
        InitEvent::Inspected {
            config_exists: true,
            keys: Vec::new(),
            account: false,
        },
        &cx,
    );
    assert!(
        matches!(exists, Err(InitError::Failed(message)) if message.contains("already exists"))
    );

    let (mut state, effects) = init_after_health(
        init_context(Some("Acme"), None),
        inspected(1, false),
        false,
        &mut coverage,
    )
    .expect("the only key creates");
    assert!(matches!(
        effects.as_slice(),
        [InitEffect::PromptGenesis {
            mattrax: false,
            problem: None
        }]
    ));
    for refused in [
        genesis(
            GenesisProvider::Mattrax,
            AdministratorBy::Email,
            "ada@example.com",
        ),
        genesis(oidc(), AdministratorBy::Email, "not an email"),
        genesis(oidc(), AdministratorBy::Subject, "  "),
    ] {
        let (next, effects) = step::<Init>(state.as_ref(), refused, &cx, &mut coverage);
        assert!(matches!(
            effects.as_slice(),
            [InitEffect::PromptGenesis {
                problem: Some(_),
                ..
            }]
        ));
        state = next;
    }
    let (state, effects) = step::<Init>(
        state.as_ref(),
        genesis(oidc(), AdministratorBy::Email, "ada@example.com"),
        &cx,
        &mut coverage,
    );
    assert!(matches!(
        effects.as_slice(),
        [InitEffect::SignKeyGrant { key_id, .. }] if key_id == "id-laptop"
    ));
    let (state, effects) = step::<Init>(
        state.as_ref(),
        InitEvent::Granted(Ok("grant".to_owned())),
        &cx,
        &mut coverage,
    );
    let [InitEffect::CreateTenant { grant, config, .. }] = effects.as_slice() else {
        panic!("expected CreateTenant, got {effects:?}");
    };
    assert_eq!(grant, "grant");
    let config = config.as_ref().expect("a key grant carries its genesis");
    assert_eq!(
        config.tenant.access[0].email.as_deref(),
        Some("ada@example.com")
    );
    finish_init(state, &mut coverage);
}

#[test]
fn init_through_services_signs_in_to_the_account_and_asks_for_a_name() {
    let mut coverage = Coverage::new::<Init>();
    let cx = cx_at(0);
    let (state, effects) = init_after_health(
        init_context(None, None),
        inspected(0, false),
        true,
        &mut coverage,
    )
    .expect("services creates");
    assert!(matches!(effects.as_slice(), [InitEffect::SignInAccount]));
    let (state, effects) = step::<Init>(
        state.as_ref(),
        InitEvent::AccountSignedIn(Ok(())),
        &cx,
        &mut coverage,
    );
    assert!(matches!(effects.as_slice(), [InitEffect::PromptName]));
    let (state, effects) = step::<Init>(
        state.as_ref(),
        InitEvent::NameEntered("  ".to_owned()),
        &cx,
        &mut coverage,
    );
    assert!(matches!(effects.as_slice(), [InitEffect::PromptName]));
    let (state, effects) = step::<Init>(
        state.as_ref(),
        InitEvent::NameEntered("Acme".to_owned()),
        &cx,
        &mut coverage,
    );
    assert!(matches!(
        effects.as_slice(),
        [InitEffect::RequestServicesGrant { .. }]
    ));
    let (state, effects) = step::<Init>(
        state.as_ref(),
        InitEvent::Granted(Ok("grant".to_owned())),
        &cx,
        &mut coverage,
    );
    assert!(matches!(
        effects.as_slice(),
        [InitEffect::CreateTenant { config: None, .. }]
    ));
    finish_init(state, &mut coverage);
}

#[tear_pbt::test]
fn init_uses_the_only_local_key_or_the_named_one_and_otherwise_services(
    count: u8,
    named: Option<u8>,
    services: bool,
) {
    let count = usize::from(count % 4);
    let named = named.map(|pick| KEY_NAMES[usize::from(pick) % KEY_NAMES.len()]);
    let mut coverage = Coverage::new::<Init>();
    let result = init_after_health(
        init_context(Some("Acme"), named),
        inspected(count, true),
        services,
        &mut coverage,
    );
    let local = local_keys(count);
    let expected = match named {
        Some(name) => local
            .iter()
            .find(|key| key.name == name)
            .map(|key| Creator::Key { id: key.id.clone() }),
        None if count == 1 => Some(Creator::Key {
            id: local[0].id.clone(),
        }),
        None if count == 0 && services => Some(Creator::Services {
            server_key: "sha256:00".to_owned(),
        }),
        None => None,
    };
    match (expected, result) {
        (Some(Creator::Key { .. }), Ok((_, effects))) => {
            assert!(matches!(
                effects.as_slice(),
                [InitEffect::PromptGenesis { .. }]
            ));
        }
        (Some(Creator::Services { server_key }), Ok((_, effects))) => {
            assert!(matches!(
                effects.as_slice(),
                [InitEffect::RequestServicesGrant { server_key: got, .. }] if *got == server_key
            ));
        }
        (None, Err(InitError::Failed(message))) => {
            assert!(message.contains("creator-key") || message.contains("--key"));
        }
        (expected, result) => panic!("expected {expected:?}, got {:?}", result.map(|r| r.1)),
    }
}

fn init_event(byte: u8) -> InitEvent {
    match byte % 12 {
        0 => InitEvent::Begin {
            context: init_context((byte & 0x10 != 0).then_some("Acme"), None),
        },
        1 => InitEvent::Inspected {
            config_exists: byte & 0x80 != 0,
            keys: local_keys(usize::from(byte >> 4) % 3),
            account: byte & 0x40 != 0,
        },
        2 => InitEvent::HealthChecked(Ok(health(byte & 0x10 != 0))),
        3 => InitEvent::AccountSignedIn(Ok(())),
        4 => InitEvent::NameEntered(if byte & 0x10 == 0 { " " } else { "Acme" }.to_owned()),
        5 => genesis(
            if byte & 0x20 == 0 {
                GenesisProvider::Mattrax
            } else {
                oidc()
            },
            AdministratorBy::Email,
            if byte & 0x10 == 0 {
                "nope"
            } else {
                "ada@example.com"
            },
        ),
        6 => InitEvent::Granted(Ok("grant".to_owned())),
        7 => created(),
        8 => InitEvent::SignedIn(Ok(())),
        9 => InitEvent::ConfigExported(Ok("tenant:\n  name: Acme\n".to_owned())),
        10 => InitEvent::Written(Ok(())),
        _ => InitEvent::Granted(Err("no".to_owned())),
    }
}

#[tear_pbt::test]
fn every_accepted_init_transition_is_a_table_row(bytes: Vec<u8>) {
    let mut coverage = Coverage::new::<Init>();
    drive::<Init>(
        bytes.into_iter().map(init_event),
        &cx_at(0),
        &mut coverage,
        |_| {},
    )
    .expect("every accepted transition is a row");
}

#[test]
fn unknown_codes_decode_as_unrecognised() {
    let error: mttx_api::ApproveDeploymentError = serde_json::from_str(
        r#"{"type":"about:blank#future","title":"Conflict","status":409,"detail":"new","code":"future-code"}"#,
    )
    .expect("unknown code decodes");
    assert!(matches!(
        error,
        mttx_api::ApproveDeploymentError::Unrecognised
    ));

    let error: mttx_api::ApproveDeploymentError = serde_json::from_str(
        r#"{"type":"about:blank#unacknowledged-warnings","title":"Conflict","status":409,"detail":"warnings","code":"unacknowledged-warnings","issues":[{"code":"stale-base","pointer":"","message":"old"}]}"#,
    )
    .expect("typed warning decodes");
    assert_eq!(error.issues().len(), 1);
    match error {
        mttx_api::ApproveDeploymentError::UnacknowledgedWarnings { issues, .. } => {
            assert_eq!(issues.len(), 1);
            assert_eq!(issues[0].code, "stale-base");
        }
        other => panic!("expected warnings, got {other:?}"),
    }

    let error: mttx_api::CreateTenantError = serde_json::from_str(
        r#"{"type":"about:blank#session-expired","title":"Unauthorized","status":401,"detail":"expired","code":"session-expired"}"#,
    )
    .expect("common error decodes");
    assert!(error.is_session_expired());
    assert!(error.issues().is_empty());

    for code in [
        "invalid-secrets",
        "missing-apns",
        "missing-files",
        "invalid-config",
    ] {
        let error: mttx_api::CreateDeploymentError = serde_json::from_str(&format!(
            r#"{{"type":"about:blank#{code}","title":"Unprocessable","status":422,"detail":"bad","code":"{code}","issues":[{{"code":"{code}","pointer":"","message":"m"}}]}}"#
        ))
        .expect("issue error decodes");
        assert_eq!(error.issues().len(), 1, "{code}");
        assert_eq!(error.issues()[0].code, code);
    }
}
