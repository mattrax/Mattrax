use crate::client::DeviceGrant;
use crate::error::{ApiFailure, CallError};
use crate::init::{AdministratorBy, GenesisProvider, PendingCreator, PendingInit};
use crate::machines::{
    AccountPoll, AccountSignIn, AccountSignInEffect, AccountSignInEvent, AccountSignInState,
    GenesisAnswer, GoneReason, Init, InitContext, InitEffect, InitError, InitEvent, InitState,
    Link, LinkEffect, LinkEvent, LinkReport, LinkState, SignIn, SignInEffect, SignInError,
    SignInEvent, SignInState,
};
use crate::services::AccountDeviceCode;
use mttx_api::{
    CreateTenantError, DeviceAuthorization, DeviceAuthorizationRequest, GetSessionError, Health,
    HealthStatus, Issue, PostOAuthDeviceAuthorizationError, PostOAuthTokenError, Problem,
    ServicesMode, SessionInfo, StartTenantLinkResponse, TenantCreation, TenantLinkInfo,
    TenantLinkStatus, TenantView, Version,
};
use mttx_domain::{Actor, Tenant, TenantId, Timestamp};
use mttx_machine::{Coverage, Cx, Entropy, Kind, Machine, Table, drive, run};
use std::collections::BTreeMap;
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
    M::State: Clone,
    M::Event: Kind,
    M::State: Kind,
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

fn session(provider: &str, subject: &str) -> SessionInfo {
    SessionInfo {
        provider: provider.to_owned(),
        subject: subject.to_owned(),
        email: None,
        claims_checked_at: timestamp(1),
    }
}

fn tenant_view(active: bool) -> TenantView {
    let tenant = Tenant {
        id: tenant_id(),
        name: "Acme".to_owned(),
        domain: None,
        created_at: timestamp(1),
        active_deployment: None,
        deleted_at: None,
        restore_by: None,
    };
    TenantView {
        tenant,
        actor: Actor {
            provider: "server".to_owned(),
            subject: "subject-1".to_owned(),
            email: None,
        },
        permissions: vec!["tenants:write".to_owned()],
        warnings: Vec::new(),
        enrollment_url: None,
        link: Some(TenantLinkInfo {
            id: "tl_1".to_owned(),
            status: if active {
                TenantLinkStatus::Active
            } else {
                TenantLinkStatus::Revoked
            },
            billing_status: None,
            billing_url: None,
            last_heartbeat_at: None,
            last_error: None,
        }),
    }
}

fn api_failure<E>(error: E) -> CallError<E> {
    CallError::Api(Box::new(ApiFailure {
        status: http::StatusCode::BAD_REQUEST,
        problem: Problem::new(http::StatusCode::BAD_REQUEST, "test", "test"),
        error,
    }))
}

fn authorization() -> DeviceAuthorization {
    DeviceAuthorization {
        device_code: "dc-1".to_owned(),
        user_code: "ABCD-1234".to_owned(),
        verification_uri_complete: "https://mdm.example/approve".to_owned(),
        expires_in: 600,
        interval: 1,
    }
}

fn key_created() -> SignInEvent {
    SignInEvent::KeyCreated(Ok(crate::DpopKey::generate_with(|dst| {
        Fixed.fill_bytes(dst)
    })
    .expect("key")))
}

fn start_signin(cx: &Cx<'_>, coverage: &mut Coverage) -> SignInState {
    let (state, effects) = step::<SignIn>(None, SignInEvent::Begin { tenant: None }, cx, coverage);
    assert!(matches!(effects.as_slice(), [SignInEffect::CreateKey]));
    assert!(matches!(
        state,
        Some(SignInState::CreatingKey { tenant: None })
    ));
    let (state, effects) = step::<SignIn>(state.as_ref(), key_created(), cx, coverage);
    assert!(matches!(
        effects.as_slice(),
        [SignInEffect::RequestAuthorization { tenant: None }]
    ));
    assert!(matches!(state, Some(SignInState::Starting { .. })));
    let (state, _) = step::<SignIn>(
        state.as_ref(),
        SignInEvent::Authorized(Ok(authorization())),
        cx,
        coverage,
    );
    state.expect("awaiting approval")
}

#[test]
fn sign_in_polls_grants_and_saves() {
    let mut coverage = Coverage::new::<SignIn>();
    let cx = cx_at(0);
    let state = start_signin(&cx, &mut coverage);
    assert!(matches!(state, SignInState::AwaitingApproval { .. }));

    let (state, effects) = step::<SignIn>(
        Some(&state),
        SignInEvent::Polled(Err(api_failure(PostOAuthTokenError::AuthorizationPending))),
        &cx,
        &mut coverage,
    );
    assert!(matches!(effects.as_slice(), [SignInEffect::Sleep(_)]));
    let (state, effects) =
        step::<SignIn>(state.as_ref(), SignInEvent::Due, &cx_at(1), &mut coverage);
    assert!(matches!(
        effects.as_slice(),
        [SignInEffect::PollToken { .. }]
    ));
    assert!(!format!("{effects:?}").contains(&authorization().device_code));

    let (state, effects) = step::<SignIn>(
        state.as_ref(),
        SignInEvent::Polled(Ok(DeviceGrant {
            access_token: "secret-access-token".to_owned(),
            token_type: "DPoP".to_owned(),
        })),
        &cx_at(1),
        &mut coverage,
    );
    assert!(matches!(
        effects.as_slice(),
        [SignInEffect::CheckSession { .. }]
    ));
    assert!(!format!("{effects:?}").contains("secret-access-token"));
    assert!(matches!(
        state,
        Some(SignInState::Granted { ref token, session: None, .. }) if token == "secret-access-token"
    ));

    let (state, effects) = step::<SignIn>(
        state.as_ref(),
        SignInEvent::Session(Ok(session("server", "subject-1"))),
        &cx_at(1),
        &mut coverage,
    );
    assert!(matches!(
        effects.as_slice(),
        [SignInEffect::SaveCredential(credential)] if credential.token == "secret-access-token"
    ));
    assert!(!format!("{effects:?}").contains("secret-access-token"));
    let (state, effects) = step::<SignIn>(
        state.as_ref(),
        SignInEvent::Saved(Ok(())),
        &cx_at(1),
        &mut coverage,
    );
    assert!(effects.is_empty());
    assert!(matches!(state, Some(SignInState::Saved)));
}

#[test]
fn sign_in_denial_expiry_and_timeout_end_gone() {
    for (event, expected) in [
        (
            SignInEvent::Polled(Err(api_failure(PostOAuthTokenError::AccessDenied))),
            GoneReason::Denied,
        ),
        (
            SignInEvent::Polled(Err(api_failure(PostOAuthTokenError::ExpiredToken))),
            GoneReason::Expired,
        ),
    ] {
        let mut coverage = Coverage::new::<SignIn>();
        let cx = cx_at(0);
        let state = start_signin(&cx, &mut coverage);
        let (state, effects) = step::<SignIn>(Some(&state), event, &cx, &mut coverage);
        assert!(matches!(state, Some(SignInState::Gone)));
        assert!(matches!(effects.as_slice(), [SignInEffect::Abort(reason)] if *reason == expected));
    }

    let mut coverage = Coverage::new::<SignIn>();
    let cx = cx_at(0);
    let (state, _) = step::<SignIn>(
        None,
        SignInEvent::Begin { tenant: None },
        &cx,
        &mut coverage,
    );
    let (state, _) = step::<SignIn>(state.as_ref(), key_created(), &cx, &mut coverage);
    let mut auth = authorization();
    auth.expires_in = 0;
    let (state, _) = step::<SignIn>(
        state.as_ref(),
        SignInEvent::Authorized(Ok(auth)),
        &cx,
        &mut coverage,
    );
    let state = state.expect("awaiting approval");
    let (state, effects) = step::<SignIn>(
        Some(&state),
        SignInEvent::Polled(Err(api_failure(PostOAuthTokenError::AuthorizationPending))),
        &cx,
        &mut coverage,
    );
    assert!(matches!(state, Some(SignInState::Gone)));
    assert!(matches!(
        effects.as_slice(),
        [SignInEffect::Abort(GoneReason::TimedOut)]
    ));
}

#[test]
fn link_treats_an_active_link_as_success() {
    let mut coverage = Coverage::new::<Link>();
    let cx = cx_at(0);
    let (state, effects) = step::<Link>(None, LinkEvent::Begin, &cx, &mut coverage);
    assert!(matches!(effects.as_slice(), [LinkEffect::CheckTenant]));
    let (state, effects) = step::<Link>(
        state.as_ref(),
        LinkEvent::TenantChecked(Ok(tenant_view(true))),
        &cx,
        &mut coverage,
    );
    assert!(matches!(
        effects.as_slice(),
        [LinkEffect::Report(LinkReport::AlreadyLinked)]
    ));
    assert!(matches!(state, Some(LinkState::Linked)));
}

#[test]
fn link_polls_until_active_and_times_out() {
    let mut coverage = Coverage::new::<Link>();
    let cx = cx_at(0);
    let (state, _) = step::<Link>(None, LinkEvent::Begin, &cx, &mut coverage);
    let (state, _) = step::<Link>(
        state.as_ref(),
        LinkEvent::TenantChecked(Ok(tenant_view(false))),
        &cx,
        &mut coverage,
    );
    let (state, effects) = step::<Link>(
        state.as_ref(),
        LinkEvent::Started(Ok(StartTenantLinkResponse {
            approve_url: "https://mdm.example/link".to_owned(),
            expires_at: timestamp(60),
        })),
        &cx,
        &mut coverage,
    );
    assert!(
        effects
            .iter()
            .any(|effect| matches!(effect, LinkEffect::PollTenant))
    );
    let (state, _) = step::<Link>(
        state.as_ref(),
        LinkEvent::Polled(Ok(tenant_view(false))),
        &cx,
        &mut coverage,
    );
    let (state, _) = step::<Link>(state.as_ref(), LinkEvent::Due, &cx_at(2), &mut coverage);
    let (state, effects) = step::<Link>(
        state.as_ref(),
        LinkEvent::Polled(Ok(tenant_view(true))),
        &cx_at(2),
        &mut coverage,
    );
    assert!(matches!(
        effects.as_slice(),
        [LinkEffect::Report(LinkReport::Linked)]
    ));
    assert!(matches!(state, Some(LinkState::Linked)));

    let mut coverage = Coverage::new::<Link>();
    let (state, _) = step::<Link>(None, LinkEvent::Begin, &cx, &mut coverage);
    let (state, _) = step::<Link>(
        state.as_ref(),
        LinkEvent::TenantChecked(Ok(tenant_view(false))),
        &cx,
        &mut coverage,
    );
    let (state, _) = step::<Link>(
        state.as_ref(),
        LinkEvent::Started(Ok(StartTenantLinkResponse {
            approve_url: "https://mdm.example/link".to_owned(),
            expires_at: timestamp(60),
        })),
        &cx,
        &mut coverage,
    );
    let (state, _) = step::<Link>(
        state.as_ref(),
        LinkEvent::Polled(Ok(tenant_view(false))),
        &cx,
        &mut coverage,
    );
    let (state, _) = step::<Link>(state.as_ref(), LinkEvent::Due, &cx_at(60), &mut coverage);
    assert!(matches!(state, Some(LinkState::TimedOut)));
}

#[test]
fn sign_in_fails_when_no_key_can_be_made() {
    let cx = cx_at(0);
    let mut coverage = Coverage::new::<SignIn>();
    let (state, _) = step::<SignIn>(
        None,
        SignInEvent::Begin { tenant: None },
        &cx,
        &mut coverage,
    );
    let result = run::<SignIn>(
        state.as_ref(),
        SignInEvent::KeyCreated(Err("no entropy".to_owned())),
        &cx,
    );
    assert!(matches!(result, Err(SignInError::Key(message)) if message == "no entropy"));
}

fn pending(creator: PendingCreator) -> PendingInit {
    PendingInit {
        server: "https://mdm.example".to_owned(),
        name: "Acme".to_owned(),
        tenant_id: tenant_id(),
        creator,
        genesis: None,
    }
}

fn init_context(name: Option<&str>) -> InitContext {
    InitContext {
        config_path: PathBuf::from("/repo/mattrax.yaml"),
        pending_path: PathBuf::from("/repo/mattrax.yaml.pending"),
        server: "https://mdm.example".to_owned(),
        name: name.map(str::to_owned),
    }
}

fn health(keys: &[&str], services: bool) -> Health {
    Health {
        version: Version {
            major: 1,
            minor: 0,
            patch: 0,
        },
        storage: HealthStatus::Ok,
        depot: HealthStatus::Ok,
        services: if services {
            ServicesMode::SelfHosted
        } else {
            ServicesMode::Off
        },
        tenant_creation: TenantCreation {
            services,
            keys: keys.iter().map(|key| (*key).to_owned()).collect(),
        },
    }
}

fn key(id: &str) -> PendingCreator {
    PendingCreator::Key { id: id.to_owned() }
}

fn ids(ids: &[&str]) -> InitEvent {
    InitEvent::KeysListed(Ok(ids.iter().map(|id| (*id).to_owned()).collect()))
}

fn created() -> InitEvent {
    InitEvent::TenantCreated(Ok(mttx_api::CreateTenantResponse {
        tenant: tenant_view(false).tenant,
    }))
}

fn genesis(provider: GenesisProvider, administrator: &str) -> InitEvent {
    InitEvent::GenesisEntered(GenesisAnswer {
        provider,
        by: AdministratorBy::Email,
        administrator: administrator.to_owned(),
    })
}

fn genesis_by_subject(provider: GenesisProvider, subject: &str) -> InitEvent {
    InitEvent::GenesisEntered(GenesisAnswer {
        provider,
        by: AdministratorBy::Subject,
        administrator: subject.to_owned(),
    })
}

fn oidc() -> GenesisProvider {
    GenesisProvider::Oidc {
        issuer: "https://idp.example".to_owned(),
        client_id: "mdm".to_owned(),
    }
}

/// Starts init with no configuration and `pending`, and answers the health check.
fn init_after_health(
    name: Option<&str>,
    pending: Option<PendingInit>,
    health: Health,
    cx: &Cx<'_>,
    coverage: &mut Coverage,
) -> Result<(Option<InitState>, Vec<InitEffect>), InitError> {
    let (state, _) = step::<Init>(
        None,
        InitEvent::Begin {
            context: init_context(name),
        },
        cx,
        coverage,
    );
    let (state, effects) = step::<Init>(
        state.as_ref(),
        InitEvent::PathsChecked {
            config_exists: false,
            config_tenant: None,
            pending,
        },
        cx,
        coverage,
    );
    assert!(matches!(
        effects.as_slice(),
        [InitEffect::CheckHealth { .. }]
    ));
    let transition = run::<Init>(state.as_ref(), InitEvent::HealthChecked(Ok(health)), cx)?;
    coverage
        .record::<Init>(&transition)
        .expect("transition is a table row");
    let (_, next) = transition.into_parts();
    Ok((next.state, next.effects))
}

fn finish_init(
    state: Option<InitState>,
    cx: &Cx<'_>,
    coverage: &mut Coverage,
) -> Option<InitState> {
    let (state, effects) = step::<Init>(state.as_ref(), created(), cx, coverage);
    assert!(matches!(
        effects.as_slice(),
        [InitEffect::SignInToTenant { .. }]
    ));
    let (state, effects) = step::<Init>(state.as_ref(), InitEvent::SignedIn(Ok(())), cx, coverage);
    assert!(matches!(
        effects.as_slice(),
        [InitEffect::ExportConfig { .. }]
    ));
    let (state, effects) = step::<Init>(
        state.as_ref(),
        InitEvent::ConfigExported(Ok("tenant:\n  name: Acme\n".to_owned())),
        cx,
        coverage,
    );
    assert!(matches!(
        effects.as_slice(),
        [InitEffect::WriteConfig { contents, .. }] if contents.contains("server: \"https://mdm.example\"")
    ));
    let (state, effects) = step::<Init>(state.as_ref(), InitEvent::Written(Ok(())), cx, coverage);
    assert!(matches!(
        effects.as_slice(),
        [InitEffect::RemovePending { .. }]
    ));
    state
}

#[test]
fn init_with_a_trusted_local_key_creates_the_genesis_it_is_given() {
    let mut coverage = Coverage::new::<Init>();
    let cx = cx_at(0);
    let (state, effects) = init_after_health(
        Some("Acme"),
        None,
        health(&["k1"], false),
        &cx,
        &mut coverage,
    )
    .expect("creation is on");
    assert!(matches!(effects.as_slice(), [InitEffect::ListCreatorKeys]));
    let (state, effects) = step::<Init>(state.as_ref(), ids(&["k0", "k1"]), &cx, &mut coverage);
    assert!(matches!(
        effects.as_slice(),
        [InitEffect::PromptGenesis {
            mattrax: false,
            problem: None
        }]
    ));
    let (state, effects) = step::<Init>(
        state.as_ref(),
        genesis(GenesisProvider::Mattrax, "ada@example.com"),
        &cx,
        &mut coverage,
    );
    assert!(matches!(
        effects.as_slice(),
        [InitEffect::PromptGenesis {
            problem: Some(_),
            ..
        }]
    ));
    let (state, effects) = step::<Init>(
        state.as_ref(),
        genesis(oidc(), "not an email"),
        &cx,
        &mut coverage,
    );
    assert!(matches!(
        effects.as_slice(),
        [InitEffect::PromptGenesis {
            problem: Some(_),
            ..
        }]
    ));
    let (state, effects) = step::<Init>(
        state.as_ref(),
        genesis_by_subject(oidc(), "  "),
        &cx,
        &mut coverage,
    );
    assert!(matches!(
        effects.as_slice(),
        [InitEffect::PromptGenesis {
            problem: Some(_),
            ..
        }]
    ));
    let (state, effects) = step::<Init>(
        state.as_ref(),
        genesis(oidc(), "ada@example.com"),
        &cx,
        &mut coverage,
    );
    assert!(matches!(
        effects.as_slice(),
        [InitEffect::WritePending { pending, .. }]
            if pending.creator == key("k1") && pending.genesis.is_some()
    ));
    let (state, effects) = step::<Init>(
        state.as_ref(),
        InitEvent::PendingWritten(Ok(())),
        &cx,
        &mut coverage,
    );
    assert!(matches!(
        effects.as_slice(),
        [InitEffect::SignKeyGrant { key_id, .. }] if key_id == "k1"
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
    assert_eq!(config.tenant.providers.len(), 1);
    assert_eq!(
        config.tenant.access[0].email.as_deref(),
        Some("ada@example.com")
    );
    let state = finish_init(state, &cx, &mut coverage);
    assert!(matches!(state, Some(InitState::Done)));
}

#[test]
fn init_through_services_signs_in_to_the_account_and_asks_for_a_name() {
    let mut coverage = Coverage::new::<Init>();
    let cx = cx_at(0);
    let (state, effects) = init_after_health(None, None, health(&[], true), &cx, &mut coverage)
        .expect("creation is on");
    assert!(matches!(effects.as_slice(), [InitEffect::CheckAccount]));
    let (state, effects) = step::<Init>(
        state.as_ref(),
        InitEvent::AccountChecked(false),
        &cx,
        &mut coverage,
    );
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
        [InitEffect::WritePending { pending, .. }]
            if pending.creator == PendingCreator::Services && pending.genesis.is_none()
    ));
    let (state, effects) = step::<Init>(
        state.as_ref(),
        InitEvent::PendingWritten(Ok(())),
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
    let state = finish_init(state, &cx, &mut coverage);
    assert!(matches!(state, Some(InitState::Done)));
}

#[test]
fn init_without_a_usable_creator_explains_how_to_get_one() {
    let mut coverage = Coverage::new::<Init>();
    let cx = cx_at(0);
    let off = init_after_health(None, None, health(&[], false), &cx, &mut coverage);
    assert!(
        matches!(off, Err(InitError::CreationOff(message)) if message.contains("MATTRAX_TENANT_CREATORS"))
    );

    let (state, _) = init_after_health(
        Some("Acme"),
        None,
        health(&["k1"], true),
        &cx,
        &mut coverage,
    )
    .expect("creation is on");
    let (state, effects) = step::<Init>(state.as_ref(), ids(&["k2"]), &cx, &mut coverage);
    assert!(matches!(effects.as_slice(), [InitEffect::CheckAccount]));
    let (_, effects) = step::<Init>(
        state.as_ref(),
        InitEvent::AccountChecked(true),
        &cx,
        &mut coverage,
    );
    assert!(matches!(
        effects.as_slice(),
        [InitEffect::WritePending { .. }]
    ));

    let (state, _) = init_after_health(None, None, health(&["k1"], false), &cx, &mut coverage)
        .expect("creation is on");
    let refused = run::<Init>(state.as_ref(), ids(&["k2"]), &cx);
    assert!(matches!(refused, Err(InitError::CreationOff(message)) if message.contains("k1")));
}

#[test]
fn init_resumes_a_pending_tenant_with_the_creator_that_started_it() {
    let mut coverage = Coverage::new::<Init>();
    let cx = cx_at(0);
    let (state, _) = init_after_health(
        None,
        Some(pending(key("k1"))),
        health(&["k1"], true),
        &cx,
        &mut coverage,
    )
    .expect("the key is trusted");
    let (_, effects) = step::<Init>(state.as_ref(), ids(&["k1"]), &cx, &mut coverage);
    assert!(matches!(
        effects.as_slice(),
        [InitEffect::SignKeyGrant { tenant_id: id, .. }] if *id == tenant_id()
    ));

    let (state, _) = init_after_health(
        None,
        Some(pending(key("k1"))),
        health(&["k1"], true),
        &cx,
        &mut coverage,
    )
    .expect("the key is trusted");
    assert!(run::<Init>(state.as_ref(), ids(&["k2"]), &cx).is_err());

    let (state, _) = init_after_health(
        None,
        Some(pending(PendingCreator::Services)),
        health(&[], true),
        &cx,
        &mut coverage,
    )
    .expect("services creates");
    let (_, effects) = step::<Init>(
        state.as_ref(),
        InitEvent::AccountChecked(true),
        &cx,
        &mut coverage,
    );
    assert!(matches!(
        effects.as_slice(),
        [InitEffect::RequestServicesGrant { .. }]
    ));

    let untrusted = init_after_health(
        None,
        Some(pending(key("k1"))),
        health(&["k2"], true),
        &cx,
        &mut coverage,
    );
    assert!(matches!(untrusted, Err(InitError::CreationOff(_))));
}

#[test]
fn init_reports_a_finished_run_and_a_tenant_id_another_creator_holds() {
    let mut coverage = Coverage::new::<Init>();
    let cx = cx_at(0);
    let (state, _) = step::<Init>(
        None,
        InitEvent::Begin {
            context: init_context(None),
        },
        &cx,
        &mut coverage,
    );
    let p = pending(PendingCreator::Services);
    let (state, effects) = step::<Init>(
        state.as_ref(),
        InitEvent::PathsChecked {
            config_exists: true,
            config_tenant: Some(p.tenant_id.clone()),
            pending: Some(p),
        },
        &cx,
        &mut coverage,
    );
    assert!(
        effects
            .iter()
            .any(|effect| matches!(effect, InitEffect::RemovePending { .. }))
    );
    assert!(matches!(state, Some(InitState::Done)));

    let (state, _) = init_after_health(
        None,
        Some(pending(PendingCreator::Services)),
        health(&[], true),
        &cx,
        &mut coverage,
    )
    .expect("services creates");
    let (state, _) = step::<Init>(
        state.as_ref(),
        InitEvent::AccountChecked(true),
        &cx,
        &mut coverage,
    );
    let (state, _) = step::<Init>(
        state.as_ref(),
        InitEvent::Granted(Ok("grant".to_owned())),
        &cx,
        &mut coverage,
    );
    let taken = run::<Init>(
        state.as_ref(),
        InitEvent::TenantCreated(Err(api_failure(CreateTenantError::TenantIdTaken {
            detail: String::new(),
        }))),
        &cx,
    );
    assert!(matches!(taken, Err(InitError::TenantIdTaken)));
}

fn init_event(byte: u8) -> InitEvent {
    match byte % 16 {
        0 => InitEvent::Begin {
            context: init_context(if byte & 0x10 == 0 { None } else { Some("Acme") }),
        },
        1 => InitEvent::PathsChecked {
            config_exists: byte & 0x10 != 0,
            config_tenant: (byte & 0x20 != 0).then(tenant_id),
            pending: match byte >> 6 {
                0 => None,
                1 => Some(pending(key("k1"))),
                _ => Some(pending(PendingCreator::Services)),
            },
        },
        2 => InitEvent::HealthChecked(Ok(health(
            if byte & 0x10 == 0 { &[] } else { &["k1"] },
            byte & 0x20 != 0,
        ))),
        3 => ids(if byte & 0x10 == 0 { &["k2"] } else { &["k1"] }),
        4 => InitEvent::AccountChecked(byte & 0x10 != 0),
        5 => InitEvent::AccountSignedIn(Ok(())),
        6 => InitEvent::NameEntered(if byte & 0x10 == 0 { " " } else { "Acme" }.to_owned()),
        7 => genesis(
            if byte & 0x20 == 0 {
                GenesisProvider::Mattrax
            } else {
                oidc()
            },
            if byte & 0x10 == 0 {
                "nope"
            } else {
                "ada@example.com"
            },
        ),
        8 => InitEvent::PendingWritten(Ok(())),
        9 => InitEvent::Granted(Ok("grant".to_owned())),
        10 => created(),
        11 => InitEvent::SignedIn(Ok(())),
        12 => InitEvent::ConfigExported(Ok("tenant:\n  name: Acme\n".to_owned())),
        13 => InitEvent::Written(Ok(())),
        14 => InitEvent::Granted(Err("no".to_owned())),
        _ => InitEvent::SignedIn(Err("locked out".to_owned())),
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

fn device_code(expires_in: u64) -> AccountDeviceCode {
    AccountDeviceCode {
        device_code: "secret-device-code".to_owned(),
        user_code: "ABCD-1234".to_owned(),
        verification_uri: "https://services.example/services/device".to_owned(),
        verification_uri_complete: None,
        expires_in,
        interval: 1,
    }
}

#[test]
fn account_sign_in_slows_down_when_asked_and_saves_the_account() {
    let mut coverage = Coverage::new::<AccountSignIn>();
    let cx = cx_at(0);
    let (state, effects) =
        step::<AccountSignIn>(None, AccountSignInEvent::Begin, &cx, &mut coverage);
    assert!(matches!(
        effects.as_slice(),
        [AccountSignInEffect::RequestCode]
    ));
    let (state, effects) = step::<AccountSignIn>(
        state.as_ref(),
        AccountSignInEvent::Authorized(Ok(device_code(600))),
        &cx,
        &mut coverage,
    );
    assert!(matches!(
        effects.as_slice(),
        [
            AccountSignInEffect::Announce { approve_url, .. },
            AccountSignInEffect::PollToken { .. }
        ] if approve_url == "https://services.example/services/device"
    ));
    assert!(!format!("{effects:?}").contains("secret-device-code"));
    let (state, effects) = step::<AccountSignIn>(
        state.as_ref(),
        AccountSignInEvent::Polled(Err(AccountPoll::SlowDown)),
        &cx,
        &mut coverage,
    );
    assert_eq!(
        effects,
        vec![AccountSignInEffect::Sleep(Duration::seconds(6))]
    );
    assert!(run::<AccountSignIn>(state.as_ref(), AccountSignInEvent::Due, &cx_at(1)).is_err());
    let (state, effects) = step::<AccountSignIn>(
        state.as_ref(),
        AccountSignInEvent::Due,
        &cx_at(6),
        &mut coverage,
    );
    assert!(matches!(
        effects.as_slice(),
        [AccountSignInEffect::PollToken { .. }]
    ));
    let (state, effects) = step::<AccountSignIn>(
        state.as_ref(),
        AccountSignInEvent::Polled(Ok("secret-token".to_owned())),
        &cx_at(6),
        &mut coverage,
    );
    assert!(matches!(
        effects.as_slice(),
        [AccountSignInEffect::FetchAccount { token }] if token == "secret-token"
    ));
    let (state, effects) = step::<AccountSignIn>(
        state.as_ref(),
        AccountSignInEvent::Account(Ok(Some("ada@example.com".to_owned()))),
        &cx_at(6),
        &mut coverage,
    );
    assert!(matches!(
        effects.as_slice(),
        [AccountSignInEffect::Save { token, email: Some(_) }] if token == "secret-token"
    ));
    assert!(!format!("{effects:?}").contains("secret-token"));
    let (state, _) = step::<AccountSignIn>(
        state.as_ref(),
        AccountSignInEvent::Saved(Ok(())),
        &cx_at(6),
        &mut coverage,
    );
    assert!(matches!(state, Some(AccountSignInState::Saved)));
}

#[test]
fn account_sign_in_ends_on_denial_expiry_and_its_deadline() {
    for (poll, reason) in [
        (AccountPoll::Denied, GoneReason::Denied),
        (AccountPoll::Expired, GoneReason::Expired),
    ] {
        let mut coverage = Coverage::new::<AccountSignIn>();
        let cx = cx_at(0);
        let (state, _) = step::<AccountSignIn>(None, AccountSignInEvent::Begin, &cx, &mut coverage);
        let (state, _) = step::<AccountSignIn>(
            state.as_ref(),
            AccountSignInEvent::Authorized(Ok(device_code(600))),
            &cx,
            &mut coverage,
        );
        let (state, effects) = step::<AccountSignIn>(
            state.as_ref(),
            AccountSignInEvent::Polled(Err(poll)),
            &cx,
            &mut coverage,
        );
        assert_eq!(effects, vec![AccountSignInEffect::Abort(reason)]);
        assert!(matches!(state, Some(AccountSignInState::Gone)));
    }

    let mut coverage = Coverage::new::<AccountSignIn>();
    let cx = cx_at(0);
    let (state, _) = step::<AccountSignIn>(None, AccountSignInEvent::Begin, &cx, &mut coverage);
    let (state, _) = step::<AccountSignIn>(
        state.as_ref(),
        AccountSignInEvent::Authorized(Ok(device_code(3))),
        &cx,
        &mut coverage,
    );
    let (_, effects) = step::<AccountSignIn>(
        state.as_ref(),
        AccountSignInEvent::Polled(Err(AccountPoll::SlowDown)),
        &cx,
        &mut coverage,
    );
    assert_eq!(
        effects,
        vec![AccountSignInEffect::Abort(GoneReason::TimedOut)]
    );
}

fn account_event(byte: u8) -> AccountSignInEvent {
    match byte % 8 {
        0 => AccountSignInEvent::Begin,
        1 => AccountSignInEvent::Authorized(Ok(device_code(u64::from(byte >> 4)))),
        2 => AccountSignInEvent::Polled(Ok("token".to_owned())),
        3 => AccountSignInEvent::Polled(Err(match byte >> 6 {
            0 => AccountPoll::Pending,
            1 => AccountPoll::SlowDown,
            2 => AccountPoll::Denied,
            _ => AccountPoll::Expired,
        })),
        4 => AccountSignInEvent::Due,
        5 => AccountSignInEvent::Account(Ok(None)),
        6 => AccountSignInEvent::Saved(Ok(())),
        _ => AccountSignInEvent::Account(Err("down".to_owned())),
    }
}

#[tear_pbt::test]
fn every_accepted_account_sign_in_transition_is_a_table_row(bytes: Vec<u8>, seconds: Vec<u8>) {
    let mut coverage = Coverage::new::<AccountSignIn>();
    let mut state = None;
    for (index, byte) in bytes.into_iter().enumerate() {
        let elapsed = seconds.get(index).copied().map_or(0, i64::from);
        if let Ok(transition) =
            run::<AccountSignIn>(state.as_ref(), account_event(byte), &cx_at(elapsed))
        {
            coverage
                .record::<AccountSignIn>(&transition)
                .expect("every accepted transition is a row");
            state = transition.into_parts().1.state;
        }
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

    let error: CreateTenantError = serde_json::from_str(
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
    let _: BTreeMap<String, String> = BTreeMap::new();
    let _ = (
        Issue {
            code: String::new(),
            pointer: String::new(),
            message: String::new(),
        },
        SignInError::Invalid("x"),
        InitError::Invalid("x"),
        DeviceAuthorizationRequest { tenant: None },
        GetSessionError::Unrecognised,
        PostOAuthDeviceAuthorizationError::Unrecognised,
    );
}
