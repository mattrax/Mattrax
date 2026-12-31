use crate::host::credentials::Stored;
use crate::host::credentials::{StoredAccount, StoredCredential, StoredKey};
use crate::init::{AdministratorBy, GenesisProvider};
use crate::machines::CreationCredential;
use crate::machines::{
    AccountFlow, AccountSave, Authorization, Flow, GenesisAnswer, GoneReason, Handoff, Init,
    InitContext, InitEffect, InitError, InitEvent, InitState, Poll, ServerFlow, ServerGrant,
    SignIn, SignInEffect, SignInError, SignInEvent, SignInState,
};
use crate::setup_secret::SetupSecret;
use jiff::{SignedDuration, Timestamp as JiffTimestamp};
use mttx_api::{
    EndpointError, Health, HealthStatus, ServicesHealth, ServicesState, TenantCreation, Version,
};
use mttx_domain::{DeploymentId, Tenant, TenantId, Timestamp};
use mttx_machine::check::{Limits, Spec, Stepped, explore};
use mttx_machine::{Coverage, Cx, Entropy, Kind, Machine, Table, WaitState, run};
use std::marker::PhantomData;
use std::path::PathBuf;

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
        now: JiffTimestamp::UNIX_EPOCH + SignedDuration::from_secs(seconds),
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

trait Sample: Flow {
    fn start() -> Self::Start;
    fn key() -> Self::Key;
    fn grant() -> Self::Grant;
    fn saved() -> Self::Saved;
}

impl Sample for ServerFlow {
    fn start() -> Option<TenantId> {
        None
    }

    fn key() -> crate::DpopKey {
        crate::DpopKey::generate_with(|dst| Fixed.fill_bytes(dst)).expect("key")
    }

    fn grant() -> ServerGrant {
        ServerGrant {
            token: "secret-token".to_owned(),
            identity: "saml:server".parse().expect("a provider identity"),
            email: None,
            subject: "subject-1".to_owned(),
        }
    }

    fn saved() -> (StoredCredential, Stored) {
        let credential = StoredCredential {
            email: None,
            subject: "subject-1".to_owned(),
            token: "secret-token".to_owned(),
            key: StoredKey::from_key(&Self::key()),
        };
        let stored = Stored {
            server: "https://mdm.example".to_owned(),
            identity: "saml:server".parse().expect("a provider identity"),
            replaced: false,
            previous_sign_out_error: None,
        };
        (credential, stored)
    }
}

impl Sample for AccountFlow {
    fn start() {}

    fn key() {}

    fn grant() -> String {
        "secret-token".to_owned()
    }

    fn saved() -> StoredAccount {
        StoredAccount {
            services_url: "https://mattrax.example".to_owned(),
            token: "secret-token".to_owned(),
            email: Some("ada@example.com".to_owned()),
        }
    }
}

fn authorization_with(expires_in: u64, interval: u64) -> Authorization {
    Authorization {
        device_code: "secret-device-code".to_owned(),
        handoff: Handoff {
            user_code: "ABCD-1234".to_owned(),
            verification_uri_complete: "https://mdm.example/confirm".to_owned(),
        },
        expires_in,
        interval,
    }
}

fn authorized<F: Flow>(expires_in: u64, interval: u64) -> SignInEvent<F> {
    SignInEvent::Authorized(Ok(authorization_with(expires_in, interval)))
}

fn start_signin<F: Sample>(expires_in: u64, coverage: &mut Coverage) -> Option<SignInState<F>> {
    let cx = cx_at(0);
    let (state, effects) = step::<SignIn<F>>(None, SignInEvent::Begin(F::start()), &cx, coverage);
    let state = if matches!(effects.as_slice(), [SignInEffect::CreateKey]) {
        step::<SignIn<F>>(
            state.as_ref(),
            SignInEvent::KeyCreated(Ok(F::key())),
            &cx,
            coverage,
        )
        .0
    } else {
        state
    };
    let (state, effects) =
        step::<SignIn<F>>(state.as_ref(), authorized(expires_in, 1), &cx, coverage);
    assert!(matches!(
        effects.as_slice(),
        [SignInEffect::Announce(_), SignInEffect::PollToken { .. }]
    ));
    assert!(!format!("{effects:?}").contains("secret-device-code"));
    state
}

fn polled_until_granted<F: Sample>(
    state: Option<SignInState<F>>,
    coverage: &mut Coverage,
) -> (Option<SignInState<F>>, Vec<SignInEffect<F>>) {
    let (state, effects) = step::<SignIn<F>>(
        state.as_ref(),
        SignInEvent::Polled(Err(Poll::Pending)),
        &cx_at(0),
        coverage,
    );
    assert!(matches!(effects.as_slice(), [SignInEffect::Sleep(_)]));
    let (state, _) = step::<SignIn<F>>(state.as_ref(), SignInEvent::Due, &cx_at(1), coverage);
    let (state, effects) = step::<SignIn<F>>(
        state.as_ref(),
        SignInEvent::Polled(Err(Poll::SlowDown)),
        &cx_at(1),
        coverage,
    );
    assert!(
        matches!(effects.as_slice(), [SignInEffect::Sleep(slept)] if *slept == SignedDuration::from_secs(6))
    );
    assert!(run::<SignIn<F>>(state.as_ref(), SignInEvent::Due, &cx_at(2)).is_err());
    let (state, _) = step::<SignIn<F>>(state.as_ref(), SignInEvent::Due, &cx_at(7), coverage);
    step::<SignIn<F>>(
        state.as_ref(),
        SignInEvent::Polled(Ok(F::grant())),
        &cx_at(7),
        coverage,
    )
}

#[test]
fn server_sign_in_saves_the_session_it_is_granted() {
    let mut coverage = Coverage::new::<SignIn<ServerFlow>>();
    let state = start_signin::<ServerFlow>(600, &mut coverage);
    let (state, effects) = polled_until_granted(state, &mut coverage);
    assert!(matches!(
        effects.as_slice(),
        [SignInEffect::Save((_, credential))] if credential.token == "secret-token"
    ));
    let (state, effects) = step::<SignIn<ServerFlow>>(
        state.as_ref(),
        SignInEvent::Saved(Ok(ServerFlow::saved())),
        &cx_at(7),
        &mut coverage,
    );
    assert!(matches!(
        effects.as_slice(),
        [SignInEffect::Finish((credential, _))] if credential.token == "secret-token"
    ));
    assert!(matches!(state, Some(SignInState::Saved)));
}

#[test]
fn account_sign_in_identifies_its_token_before_saving() {
    let mut coverage = Coverage::new::<SignIn<AccountFlow>>();
    let state = start_signin::<AccountFlow>(600, &mut coverage);
    let (state, effects) = polled_until_granted(state, &mut coverage);
    assert!(matches!(
        effects.as_slice(),
        [SignInEffect::Identify { pending }] if pending == "secret-token"
    ));
    let (state, effects) = step::<SignIn<AccountFlow>>(
        state.as_ref(),
        SignInEvent::Identified(Ok(Some("ada@example.com".to_owned()))),
        &cx_at(7),
        &mut coverage,
    );
    assert!(matches!(
        effects.as_slice(),
        [SignInEffect::Save(AccountSave { token, email })]
            if token == "secret-token" && email.is_some()
    ));
    let (state, effects) = step::<SignIn<AccountFlow>>(
        state.as_ref(),
        SignInEvent::Saved(Ok(AccountFlow::saved())),
        &cx_at(7),
        &mut coverage,
    );
    assert!(matches!(
        effects.as_slice(),
        [SignInEffect::Finish(account)] if account.token == "secret-token"
    ));
    assert!(matches!(state, Some(SignInState::Saved)));
}

fn ends_on_refusal<F: Sample>() {
    for (expires_in, poll, reason) in [
        (600, Poll::Denied, GoneReason::Denied),
        (600, Poll::Expired, GoneReason::Expired),
        (0, Poll::Pending, GoneReason::TimedOut),
        (3, Poll::SlowDown, GoneReason::TimedOut),
    ] {
        let mut coverage = Coverage::new::<SignIn<F>>();
        let state = start_signin::<F>(expires_in, &mut coverage);
        let (state, effects) = step::<SignIn<F>>(
            state.as_ref(),
            SignInEvent::Polled(Err(poll)),
            &cx_at(0),
            &mut coverage,
        );
        assert!(matches!(state, Some(SignInState::Gone)));
        assert!(matches!(effects.as_slice(), [SignInEffect::Abort(gone)] if *gone == reason));
    }
}

#[test]
fn sign_in_ends_on_denial_expiry_and_its_deadline() {
    ends_on_refusal::<ServerFlow>();
    ends_on_refusal::<AccountFlow>();
}

fn sign_in_event<F: Sample>(byte: u8) -> SignInEvent<F> {
    match byte % 9 {
        0 => SignInEvent::Begin(F::start()),
        1 => SignInEvent::KeyCreated(Ok(F::key())),
        2 => authorized(u64::from(byte >> 4), 1),
        3 => SignInEvent::Polled(Ok(F::grant())),
        4 => SignInEvent::Polled(Err(match byte >> 6 {
            0 => Poll::Pending,
            1 => Poll::SlowDown,
            2 => Poll::Denied,
            _ => Poll::Expired,
        })),
        5 => SignInEvent::Due,
        6 => SignInEvent::Identified(Ok(None)),
        7 => SignInEvent::Saved(Ok(F::saved())),
        _ => SignInEvent::Identified(Err("down".to_owned())),
    }
}

fn accepted_transitions_are_rows<F: Sample>(bytes: Vec<u8>, seconds: Vec<u8>) {
    let mut coverage = Coverage::new::<SignIn<F>>();
    let mut state = None;
    for (index, byte) in bytes.into_iter().enumerate() {
        let elapsed = seconds.get(index).copied().map_or(0, i64::from);
        if let Ok(transition) =
            run::<SignIn<F>>(state.as_ref(), sign_in_event::<F>(byte), &cx_at(elapsed))
        {
            coverage
                .record::<SignIn<F>>(&transition)
                .expect("every accepted transition is a row");
            state = transition.into_parts().1.state;
        }
    }
}

#[tear_pbt::test]
fn every_accepted_server_sign_in_transition_is_a_table_row(bytes: Vec<u8>, seconds: Vec<u8>) {
    accepted_transitions_are_rows::<ServerFlow>(bytes, seconds);
}

#[tear_pbt::test]
fn every_accepted_account_sign_in_transition_is_a_table_row(bytes: Vec<u8>, seconds: Vec<u8>) {
    accepted_transitions_are_rows::<AccountFlow>(bytes, seconds);
}

#[tear_pbt::test]
fn a_server_sign_in_saves_the_key_it_polled_with(seed: Vec<u8>) {
    let key = crate::DpopKey::generate_with(|dst| {
        for (index, byte) in dst.iter_mut().enumerate() {
            *byte = seed
                .get(index)
                .copied()
                .unwrap_or(u8::try_from(index).unwrap_or(7));
        }
    })
    .expect("key");
    let mut coverage = Coverage::new::<SignIn<ServerFlow>>();
    let (state, _) =
        step::<SignIn<ServerFlow>>(None, SignInEvent::Begin(None), &cx_at(0), &mut coverage);
    let (state, _) = step::<SignIn<ServerFlow>>(
        state.as_ref(),
        SignInEvent::KeyCreated(Ok(key)),
        &cx_at(0),
        &mut coverage,
    );
    let (state, effects) =
        step::<SignIn<ServerFlow>>(state.as_ref(), authorized(600, 1), &cx_at(0), &mut coverage);
    let [
        SignInEffect::Announce(_),
        SignInEffect::PollToken { key: polled, .. },
    ] = effects.as_slice()
    else {
        panic!("sign-in did not poll");
    };
    let polled = polled.thumbprint().expect("thumbprint");
    let (_, effects) = step::<SignIn<ServerFlow>>(
        state.as_ref(),
        SignInEvent::Polled(Ok(ServerFlow::grant())),
        &cx_at(0),
        &mut coverage,
    );
    let [SignInEffect::Save((_, credential))] = effects.as_slice() else {
        panic!("sign-in did not save");
    };
    let saved = StoredKey::load(&credential.key)
        .expect("stored key loads")
        .thumbprint()
        .expect("thumbprint");
    assert_eq!(saved, polled);
}

fn init_context(name: Option<&str>, secret: Option<&str>, interactive: bool) -> InitContext {
    InitContext {
        config_path: PathBuf::from("/repo/mattrax.yaml"),
        server: "https://mdm.example".to_owned(),
        hosted: false,
        name: name.map(str::to_owned),
        secret: secret.and_then(SetupSecret::new),
        interactive,
    }
}

fn health(services: bool, secret: bool) -> Health {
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
            secret,
        },
    }
}

fn inspected(account: bool) -> InitEvent {
    InitEvent::Inspected {
        config_exists: false,
        account,
    }
}

fn tenant_with(id: TenantId) -> Tenant {
    Tenant {
        id,
        name: "Acme".to_owned(),
        domain: None,
        management_host: None,
        created_at: timestamp(1),
        active_deployment: Some(DeploymentId::from_label("dpl_genesis")),
        deleted_at: None,
        restore_by: None,
    }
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
    health: Health,
    coverage: &mut Coverage,
) -> Result<(Option<InitState>, Vec<InitEffect>), InitError> {
    let cx = cx_at(0);
    let (state, _) = step::<Init>(None, InitEvent::Begin { context }, &cx, coverage);
    let (state, _) = step::<Init>(state.as_ref(), inspected, &cx, coverage);
    let transition = run::<Init>(state.as_ref(), InitEvent::HealthChecked(Ok(health)), &cx)?;
    coverage
        .record::<Init>(&transition)
        .expect("transition is a table row");
    let (_, next) = transition.into_parts();
    Ok((next.state, next.effects))
}

fn finish_init(state: Option<InitState>, server_in_config: bool, coverage: &mut Coverage) {
    let cx = cx_at(0);
    let Some(InitState::Creating { tenant_id, .. }) = state.as_ref() else {
        panic!("finish_init needs a tenant being created");
    };
    let created = InitEvent::TenantCreated(Ok(tenant_with(tenant_id.clone())));
    let (state, effects) = step::<Init>(state.as_ref(), created, &cx, coverage);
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
        [InitEffect::WriteConfig { contents, .. }] if contents.contains("server: \"https://mdm.example\"") == server_in_config
    ));
    let (state, _) = step::<Init>(state.as_ref(), InitEvent::Written(Ok(())), &cx, coverage);
    assert!(matches!(state, Some(InitState::Done)));
}

#[test]
fn init_with_a_setup_secret_creates_the_genesis_it_is_given() {
    let mut coverage = Coverage::new::<Init>();
    let cx = cx_at(0);
    let (state, _) = step::<Init>(
        None,
        InitEvent::Begin {
            context: init_context(None, None, true),
        },
        &cx,
        &mut coverage,
    );
    let exists = run::<Init>(
        state.as_ref(),
        InitEvent::Inspected {
            config_exists: true,
            account: false,
        },
        &cx,
    );
    assert!(
        matches!(exists, Err(InitError::Failed(message)) if message.contains("already exists"))
    );

    let (state, effects) = init_after_health(
        init_context(Some("Acme"), None, true),
        inspected(false),
        health(false, true),
        &mut coverage,
    )
    .expect("the setup secret is asked for");
    assert!(matches!(effects.as_slice(), [InitEffect::PromptSecret]));
    let (state, effects) = step::<Init>(
        state.as_ref(),
        InitEvent::SecretEntered("  ".to_owned()),
        &cx,
        &mut coverage,
    );
    assert!(matches!(effects.as_slice(), [InitEffect::PromptSecret]));
    let (mut state, effects) = step::<Init>(
        state.as_ref(),
        InitEvent::SecretEntered(" s3cret ".to_owned()),
        &cx,
        &mut coverage,
    );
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
    let [
        InitEffect::CreateTenant {
            credential, config, ..
        },
    ] = effects.as_slice()
    else {
        panic!("expected CreateTenant, got {effects:?}");
    };
    assert_eq!(
        credential,
        &CreationCredential::Secret(SetupSecret::new("s3cret").expect("not empty"))
    );
    let config = config.as_ref().expect("a setup secret carries its genesis");
    assert_eq!(
        config.tenant.access[0].email.as_deref(),
        Some("ada@example.com")
    );
    finish_init(state, true, &mut coverage);
}

#[tear_pbt::test]
fn init_through_services_signs_in_to_the_account_and_asks_for_a_name(hosted: bool) {
    let mut coverage = Coverage::new::<Init>();
    let cx = cx_at(0);
    let (state, effects) = init_after_health(
        InitContext {
            hosted,
            ..init_context(None, None, false)
        },
        inspected(false),
        health(true, false),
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
        [InitEffect::CreateTenant {
            credential: CreationCredential::Grant(_),
            config: None,
            ..
        }]
    ));
    finish_init(state, !hosted, &mut coverage);
}

#[tear_pbt::test]
fn init_uses_the_given_secret_or_else_services_or_else_asks_for_a_secret(
    given: bool,
    services: bool,
    secret_allowed: bool,
    interactive: bool,
) {
    let mut coverage = Coverage::new::<Init>();
    let result = init_after_health(
        init_context(Some("Acme"), given.then_some("s3cret"), interactive),
        inspected(true),
        health(services, secret_allowed),
        &mut coverage,
    );
    match result.map(|(_, effects)| effects) {
        Ok(effects) if given && secret_allowed => {
            assert!(matches!(
                effects.as_slice(),
                [InitEffect::PromptGenesis { .. }]
            ));
        }
        Ok(effects) if !given && services => {
            assert!(matches!(
                effects.as_slice(),
                [InitEffect::RequestServicesGrant { server_key, .. }] if server_key == "sha256:00"
            ));
        }
        Ok(effects) if !given && secret_allowed && interactive => {
            assert!(matches!(effects.as_slice(), [InitEffect::PromptSecret]));
        }
        Err(InitError::Failed(message))
            if (given && !secret_allowed) || (!given && !services && !secret_allowed) =>
        {
            assert!(message.contains("MATTRAX_TENANT_CREATORS"), "{message}");
        }
        Err(InitError::Failed(message)) if !given && !services && !interactive => {
            assert!(message.contains("--secret"), "{message}");
        }
        other => panic!("unexpected {other:?}"),
    }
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
        r#"{"type":"about:blank#unacknowledged-warnings","title":"Conflict","status":409,"detail":"warnings","code":"unacknowledged-warnings","issues":[{"code":"stale-base","pointer":"","message":"old","severity":"warning"}]}"#,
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

    let error: mttx_api::GetTenantError = serde_json::from_str(
        r#"{"type":"about:blank#session-expired","title":"Unauthorized","status":401,"detail":"expired","code":"session-expired"}"#,
    )
    .expect("common error decodes");
    assert!(error.is_session_expired());
    assert!(error.issues().is_empty());

    for code in ["invalid-secrets", "missing-apns", "invalid-config"] {
        let error: mttx_api::CreateDeploymentError = serde_json::from_str(&format!(
            r#"{{"type":"about:blank#{code}","title":"Unprocessable","status":422,"detail":"bad","code":"{code}","issues":[{{"code":"{code}","pointer":"","message":"m","severity":"error"}}]}}"#
        ))
        .expect("issue error decodes");
        assert_eq!(error.issues().len(), 1, "{code}");
        assert_eq!(error.issues()[0].code, code);
    }
    let error: mttx_api::CommitDeploymentError = serde_json::from_str(
        r#"{"type":"about:blank#missing-files","title":"Unprocessable","status":422,"detail":"bad","code":"missing-files","issues":[{"code":"missing-file","pointer":"","message":"m","severity":"error"}]}"#,
    )
    .expect("issue error decodes");
    assert_eq!(error.issues().len(), 1);
    assert_eq!(error.issues()[0].code, "missing-file");
}

struct SignInSpec<F>(PhantomData<F>);

fn shifted(at: JiffTimestamp, seconds: i64) -> JiffTimestamp {
    at.checked_add(SignedDuration::from_secs(seconds))
        .expect("clocks stay in range")
}

fn deadline_of<F: Flow>(state: &SignInState<F>) -> Option<JiffTimestamp> {
    match state {
        SignInState::AwaitingHandoff {
            wait: WaitState::Polling { deadline, .. } | WaitState::Sleeping { deadline, .. },
            ..
        } => Some(*deadline),
        _ => None,
    }
}

impl<F: Sample> Spec for SignInSpec<F> {
    type Machine = SignIn<F>;
    type Key = String;

    fn key(&self, state: Option<&SignInState<F>>) -> String {
        match state {
            None => "_".to_owned(),
            Some(SignInState::CreatingKey { start }) => format!("CreatingKey {start:?}"),
            Some(SignInState::Starting { .. }) => "Starting".to_owned(),
            Some(SignInState::AwaitingHandoff {
                device_code, wait, ..
            }) => format!("AwaitingHandoff {device_code} {wait:?}"),
            Some(SignInState::Granted { pending }) => format!("Granted {pending:?}"),
            Some(SignInState::Saving) => "Saving".to_owned(),
            Some(SignInState::Saved) => "Saved".to_owned(),
            Some(SignInState::Gone) => "Gone".to_owned(),
        }
    }

    fn clocks(&self, state: Option<&SignInState<F>>) -> Vec<JiffTimestamp> {
        let start = JiffTimestamp::UNIX_EPOCH;
        match state {
            Some(SignInState::AwaitingHandoff {
                wait: WaitState::Polling { deadline, .. },
                ..
            }) => vec![start, shifted(*deadline, -1), *deadline],
            Some(SignInState::AwaitingHandoff {
                wait:
                    WaitState::Sleeping {
                        deadline, next_at, ..
                    },
                ..
            }) => vec![shifted(*next_at, -1), *next_at, *deadline],
            _ => vec![start],
        }
    }

    fn events(&self, _state: Option<&SignInState<F>>, _now: JiffTimestamp) -> Vec<SignInEvent<F>> {
        let mut events = vec![
            SignInEvent::Begin(F::start()),
            SignInEvent::KeyCreated(Ok(F::key())),
            SignInEvent::KeyCreated(Err("key failed".to_owned())),
            SignInEvent::Authorized(Err("authorization failed".to_owned())),
            SignInEvent::Polled(Ok(F::grant())),
            SignInEvent::Polled(Err(Poll::Pending)),
            SignInEvent::Polled(Err(Poll::SlowDown)),
            SignInEvent::Polled(Err(Poll::Denied)),
            SignInEvent::Polled(Err(Poll::Expired)),
            SignInEvent::Polled(Err(Poll::Failed("down".to_owned()))),
            SignInEvent::Due,
            SignInEvent::Identified(Ok(None)),
            SignInEvent::Identified(Ok(Some("ada@example.com".to_owned()))),
            SignInEvent::Identified(Err("down".to_owned())),
            SignInEvent::Saved(Ok(F::saved())),
            SignInEvent::Saved(Err("down".to_owned())),
        ];
        for expires_in in [0, 12, u64::MAX] {
            for interval in [0, 5, u64::MAX] {
                events.push(authorized(expires_in, interval));
            }
        }
        events
    }

    fn label(&self, event: &SignInEvent<F>) -> String {
        match event {
            SignInEvent::Begin(_) => "Begin".to_owned(),
            SignInEvent::KeyCreated(Ok(_)) => "KeyCreated(ok)".to_owned(),
            SignInEvent::KeyCreated(Err(_)) => "KeyCreated(err)".to_owned(),
            SignInEvent::Authorized(Ok(authorization)) => format!(
                "Authorized(expires_in {}, interval {})",
                authorization.expires_in, authorization.interval
            ),
            SignInEvent::Authorized(Err(_)) => "Authorized(err)".to_owned(),
            SignInEvent::Polled(Ok(_)) => "Polled(granted)".to_owned(),
            SignInEvent::Polled(Err(poll)) => format!("Polled({poll:?})"),
            SignInEvent::Due => "Due".to_owned(),
            SignInEvent::Identified(Ok(None)) => "Identified(none)".to_owned(),
            SignInEvent::Identified(Ok(Some(_))) => "Identified(email)".to_owned(),
            SignInEvent::Identified(Err(_)) => "Identified(err)".to_owned(),
            SignInEvent::Saved(Ok(_)) => "Saved(ok)".to_owned(),
            SignInEvent::Saved(Err(_)) => "Saved(err)".to_owned(),
        }
    }

    fn invariant(&self, state: Option<&SignInState<F>>) -> Result<(), String> {
        match state {
            Some(SignInState::AwaitingHandoff { wait, .. }) => match wait {
                WaitState::Polling { interval, .. } | WaitState::Sleeping { interval, .. }
                    if interval.is_positive() =>
                {
                    Ok(())
                }
                _ => Err(format!(
                    "an awaiting sign-in must poll or sleep at a positive interval, not {wait:?}"
                )),
            },
            _ => Ok(()),
        }
    }

    fn step(&self, stepped: &Stepped<'_, SignIn<F>>) -> Result<(), String> {
        let Ok(next) = stepped.outcome else {
            return Ok(());
        };
        let Some(to) = next.state.as_ref() else {
            return Ok(());
        };
        if matches!(to, SignInState::Granted { .. })
            && !matches!(stepped.event, SignInEvent::Polled(Ok(_)))
        {
            return Err("a token is granted only by a successful poll".to_owned());
        }
        let polls = next
            .effects
            .iter()
            .any(|effect| matches!(effect, SignInEffect::PollToken { .. }));
        if polls && deadline_of(to).is_some_and(|deadline| stepped.now > deadline) {
            return Err("a poll is sent after the device code's deadline".to_owned());
        }
        Ok(())
    }

    fn answers(&self, effect: &SignInEffect<F>) -> Vec<SignInEvent<F>> {
        match effect {
            SignInEffect::CreateKey => vec![SignInEvent::KeyCreated(Ok(F::key()))],
            SignInEffect::RequestAuthorization { .. } => vec![authorized(600, 5)],
            SignInEffect::Announce(_) | SignInEffect::Abort(_) | SignInEffect::Finish(_) => {
                Vec::new()
            }
            SignInEffect::PollToken { .. } => vec![
                SignInEvent::Polled(Ok(F::grant())),
                SignInEvent::Polled(Err(Poll::Pending)),
                SignInEvent::Polled(Err(Poll::SlowDown)),
                SignInEvent::Polled(Err(Poll::Denied)),
                SignInEvent::Polled(Err(Poll::Expired)),
            ],
            SignInEffect::Sleep(_) => vec![SignInEvent::Due],
            SignInEffect::Identify { .. } => vec![
                SignInEvent::Identified(Ok(None)),
                SignInEvent::Identified(Ok(Some("ada@example.com".to_owned()))),
            ],
            SignInEffect::Save(_) => vec![SignInEvent::Saved(Ok(F::saved()))],
        }
    }

    fn terminal(&self, state: Option<&SignInState<F>>) -> bool {
        matches!(state, Some(SignInState::Saved | SignInState::Gone))
    }
}

fn check_exhaustively<F: Sample>() {
    let report = explore(&SignInSpec::<F>(PhantomData), Limits::default())
        .unwrap_or_else(|violation| panic!("{violation}"));
    assert!(report.exhausted);
    assert!(report.missing.is_empty(), "{:?}", report.missing);
}

#[test]
fn sign_in_is_exhaustively_checked() {
    check_exhaustively::<ServerFlow>();
    check_exhaustively::<AccountFlow>();
}

#[test]
fn sign_in_refuses_server_times_past_the_clock_range() {
    let mut coverage = Coverage::new::<SignIn<AccountFlow>>();
    let (starting, _) =
        step::<SignIn<AccountFlow>>(None, SignInEvent::Begin(()), &cx_at(0), &mut coverage);
    assert!(matches!(
        run::<SignIn<AccountFlow>>(starting.as_ref(), authorized(u64::MAX, 1), &cx_at(0)),
        Err(SignInError::Invalid(_))
    ));
    let (waiting, _) = step::<SignIn<AccountFlow>>(
        starting.as_ref(),
        authorized(600, u64::MAX),
        &cx_at(0),
        &mut coverage,
    );
    let (state, effects) = step::<SignIn<AccountFlow>>(
        waiting.as_ref(),
        SignInEvent::Polled(Err(Poll::SlowDown)),
        &cx_at(0),
        &mut coverage,
    );
    assert!(matches!(state, Some(SignInState::Gone)));
    assert!(matches!(
        effects.as_slice(),
        [SignInEffect::Abort(GoneReason::TimedOut)]
    ));
}

struct InitSpec;

impl Spec for InitSpec {
    type Machine = Init;
    type Key = String;

    fn key(&self, state: Option<&InitState>) -> String {
        state.map_or_else(|| "None".to_owned(), |state| format!("{state:?}"))
    }

    fn events(&self, state: Option<&InitState>, _now: JiffTimestamp) -> Vec<InitEvent> {
        let mut events = Vec::new();
        for name in [None, Some("Acme")] {
            for secret in [None, Some("s3cret")] {
                for interactive in [false, true] {
                    events.push(InitEvent::Begin {
                        context: init_context(name, secret, interactive),
                    });
                }
            }
        }
        for config_exists in [false, true] {
            for account in [false, true] {
                events.push(InitEvent::Inspected {
                    config_exists,
                    account,
                });
            }
        }
        for services in [false, true] {
            for secret in [false, true] {
                events.push(InitEvent::HealthChecked(Ok(health(services, secret))));
            }
        }
        events.extend([
            InitEvent::SecretEntered(" ".to_owned()),
            InitEvent::SecretEntered("s3cret".to_owned()),
            InitEvent::AccountSignedIn(Ok(())),
            InitEvent::AccountSignedIn(Err("no".to_owned())),
            InitEvent::NameEntered(" ".to_owned()),
            InitEvent::NameEntered("Acme".to_owned()),
            InitEvent::Granted(Ok("grant".to_owned())),
            InitEvent::Granted(Err("no".to_owned())),
            InitEvent::SignedIn(Ok(())),
            InitEvent::SignedIn(Err("no".to_owned())),
            InitEvent::ConfigExported(Ok("tenant:\n  name: Acme\n".to_owned())),
            InitEvent::Written(Ok(())),
            InitEvent::Written(Err("no".to_owned())),
        ]);
        for administrator in ["nope", "ada@example.com"] {
            events.push(genesis(
                GenesisProvider::Mattrax,
                AdministratorBy::Email,
                administrator,
            ));
            events.push(genesis(oidc(), AdministratorBy::Email, administrator));
        }
        if let Some(InitState::Creating {
            tenant_id: requested,
            ..
        }) = state
        {
            events.push(InitEvent::TenantCreated(Ok(tenant_with(requested.clone()))));
            events.push(InitEvent::TenantCreated(Ok(tenant_with(tenant_id()))));
        }
        events
    }

    fn label(&self, event: &InitEvent) -> String {
        match event {
            InitEvent::TenantCreated(Ok(tenant)) => format!("TenantCreated({})", tenant.id),
            other => other.kind().to_owned(),
        }
    }

    fn step(&self, stepped: &Stepped<'_, Init>) -> Result<(), String> {
        let Ok(next) = stepped.outcome else {
            return Ok(());
        };
        if let (
            Some(InitState::Creating { tenant_id, .. }),
            Some(InitState::SigningIn { tenant_id: got, .. }),
        ) = (stepped.from, next.state.as_ref())
            && got != tenant_id
        {
            return Err(format!("created {got} but asked for {tenant_id}"));
        }
        if let Some(InitState::Creating { tenant_id, .. }) = next.state.as_ref() {
            if let Some(InitState::Granting {
                tenant_id: granted, ..
            }) = stepped.from
                && granted != tenant_id
            {
                return Err(format!("granted {granted} but created {tenant_id}"));
            }
            for effect in &next.effects {
                if let InitEffect::CreateTenant {
                    tenant_id: sent, ..
                } = effect
                    && sent != tenant_id
                {
                    return Err(format!("asked to create {sent} while creating {tenant_id}"));
                }
            }
        }
        Ok(())
    }

    fn answers(&self, effect: &InitEffect) -> Vec<InitEvent> {
        match effect {
            InitEffect::Inspect { .. } => vec![inspected(false), inspected(true)],
            InitEffect::CheckHealth { .. } => Vec::new(),
            InitEffect::SignInAccount => vec![InitEvent::AccountSignedIn(Ok(()))],
            InitEffect::PromptSecret => vec![InitEvent::SecretEntered("s3cret".to_owned())],
            InitEffect::PromptName => vec![InitEvent::NameEntered("Acme".to_owned())],
            InitEffect::PromptGenesis { .. } => {
                vec![genesis(oidc(), AdministratorBy::Email, "ada@example.com")]
            }
            InitEffect::RequestServicesGrant { .. } => {
                vec![InitEvent::Granted(Ok("grant".to_owned()))]
            }
            InitEffect::CreateTenant { tenant_id, .. } => {
                vec![InitEvent::TenantCreated(Ok(tenant_with(tenant_id.clone())))]
            }
            InitEffect::SignInToTenant { .. } => vec![InitEvent::SignedIn(Ok(()))],
            InitEffect::ExportConfig { .. } => vec![InitEvent::ConfigExported(Ok(
                "tenant:\n  name: Acme\n".to_owned(),
            ))],
            InitEffect::WriteConfig { .. } => vec![InitEvent::Written(Ok(()))],
        }
    }

    fn terminal(&self, state: Option<&InitState>) -> bool {
        matches!(state, Some(InitState::Done))
    }
}

#[test]
fn init_refuses_a_created_tenant_with_another_id() {
    let mut coverage = Coverage::new::<Init>();
    let (state, _) = init_after_health(
        init_context(Some("Acme"), Some("s3cret"), true),
        inspected(false),
        health(false, true),
        &mut coverage,
    )
    .expect("the genesis is asked for");
    let (state, _) = step::<Init>(
        state.as_ref(),
        genesis(oidc(), AdministratorBy::Email, "ada@example.com"),
        &cx_at(0),
        &mut coverage,
    );
    let refused = run::<Init>(
        state.as_ref(),
        InitEvent::TenantCreated(Ok(tenant_with(tenant_id()))),
        &cx_at(0),
    );
    assert!(
        matches!(refused, Err(InitError::Failed(message)) if message.contains("instead of the requested")),
    );
}

#[test]
fn init_is_exhaustively_checked() {
    let report =
        explore(&InitSpec, Limits::default()).unwrap_or_else(|violation| panic!("{violation}"));
    assert!(report.exhausted);
    assert!(report.missing.is_empty(), "{:?}", report.missing);
}
