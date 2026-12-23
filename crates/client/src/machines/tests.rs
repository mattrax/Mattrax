use crate::client::DeviceGrant;
use crate::error::{ApiFailure, CallError};
use crate::init::PendingInit;
use crate::machines::{
    GoneReason, Init, InitContext, InitEffect, InitError, InitEvent, InitState, Link, LinkEffect,
    LinkEvent, LinkReport, LinkState, SignIn, SignInEffect, SignInError, SignInEvent, SignInState,
};
use mttx_api::{
    DeviceAuthorization, DeviceAuthorizationRequest, GetSessionError, GetTenantError, Health,
    HealthStatus, Issue, PostOAuthDeviceAuthorizationError, PostOAuthTokenError, Problem,
    ServerProviderKind, ServicesMode, SessionInfo, StartTenantLinkResponse, TenantLinkInfo,
    TenantLinkStatus, TenantView, Version,
};
use mttx_domain::{Actor, Tenant, TenantId, Timestamp};
use mttx_machine::{Coverage, Cx, Entropy, Kind, Machine, Table, run};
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
        via_server: true,
        server_provider: ServerProviderKind::Oidc,
        can_create_tenants: true,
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

fn pending() -> PendingInit {
    PendingInit {
        server: "https://mdm.example".to_owned(),
        name: "Acme".to_owned(),
        tenant_id: tenant_id(),
        requester_provider: "server".to_owned(),
        requester_subject: "subject-1".to_owned(),
        approve_url: None,
        expires_at: None,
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

fn health() -> Health {
    Health {
        version: Version {
            major: 1,
            minor: 0,
            patch: 0,
        },
        storage: HealthStatus::Ok,
        depot: HealthStatus::Ok,
        services: ServicesMode::Off,
    }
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

fn grant() -> SignInEvent {
    SignInEvent::Polled(Ok(DeviceGrant {
        access_token: "tok".to_owned(),
        token_type: "DPoP".to_owned(),
    }))
}

fn finish_signin(
    state: InitState,
    coverage: &mut Coverage,
    cx: &Cx<'_>,
) -> (Option<InitState>, Vec<InitEffect>) {
    let (state, _) = step::<Init>(Some(&state), InitEvent::SignIn(key_created()), cx, coverage);
    let (state, _) = step::<Init>(
        state.as_ref(),
        InitEvent::SignIn(SignInEvent::Authorized(Ok(authorization()))),
        cx,
        coverage,
    );
    let (state, _) = step::<Init>(state.as_ref(), InitEvent::SignIn(grant()), cx, coverage);
    let (state, _) = step::<Init>(
        state.as_ref(),
        InitEvent::SignIn(SignInEvent::Session(Ok(session("server", "subject-1")))),
        cx,
        coverage,
    );
    step::<Init>(
        state.as_ref(),
        InitEvent::SignIn(SignInEvent::Saved(Ok(()))),
        cx,
        coverage,
    )
}

#[test]
fn init_fresh_run_creates_waits_and_writes() {
    let mut coverage = Coverage::new::<Init>();
    let cx = cx_at(0);
    let context = init_context(Some("Acme"));
    let (state, effects) = step::<Init>(None, InitEvent::Begin { context }, &cx, &mut coverage);
    assert!(matches!(effects.as_slice(), [InitEffect::CheckPath { .. }]));
    let (state, effects) = step::<Init>(
        state.as_ref(),
        InitEvent::PathsChecked {
            config_exists: false,
            config_tenant: None,
            pending: None,
        },
        &cx,
        &mut coverage,
    );
    assert!(matches!(
        effects.as_slice(),
        [InitEffect::CheckHealth { .. }]
    ));
    let (state, effects) = step::<Init>(
        state.as_ref(),
        InitEvent::HealthChecked(Ok(health())),
        &cx,
        &mut coverage,
    );
    assert!(matches!(
        effects.as_slice(),
        [InitEffect::CheckSession { .. }]
    ));
    let (state, effects) = step::<Init>(
        state.as_ref(),
        InitEvent::SessionChecked(Ok(None)),
        &cx,
        &mut coverage,
    );
    assert!(matches!(
        effects.as_slice(),
        [InitEffect::SignIn(SignInEffect::CreateKey)]
    ));
    let (state, effects) = finish_signin(state.expect("signing in"), &mut coverage, &cx);
    assert!(matches!(
        effects.as_slice(),
        [InitEffect::WritePending { .. }]
    ));
    assert!(matches!(state, Some(InitState::Reserving { .. })));
    let (state, effects) = step::<Init>(
        state.as_ref(),
        InitEvent::PendingWritten(Ok(())),
        &cx,
        &mut coverage,
    );
    assert!(matches!(
        effects.as_slice(),
        [InitEffect::CreateTenant { .. }]
    ));
    let (state, effects) = step::<Init>(
        state.as_ref(),
        InitEvent::TenantCreated(Ok(mttx_api::CreateTenantResponse::AwaitingApproval {
            tenant_id: tenant_id(),
            approve_url: "https://mdm.example/approve".to_owned(),
            expires_at: timestamp(30),
        })),
        &cx,
        &mut coverage,
    );
    assert!(
        effects
            .iter()
            .any(|effect| matches!(effect, InitEffect::PollTenant { .. }))
    );
    let (state, _) = step::<Init>(
        state.as_ref(),
        InitEvent::Polled(Err(api_failure(GetTenantError::TenantNotFound {
            detail: "not yet".to_owned(),
        }))),
        &cx,
        &mut coverage,
    );
    let (state, _) = step::<Init>(state.as_ref(), InitEvent::Due, &cx_at(2), &mut coverage);
    let (state, effects) = step::<Init>(
        state.as_ref(),
        InitEvent::Polled(Ok(tenant_view(false))),
        &cx_at(2),
        &mut coverage,
    );
    assert!(matches!(
        effects.as_slice(),
        [InitEffect::ExportConfig { .. }]
    ));
    let (state, effects) = step::<Init>(
        state.as_ref(),
        InitEvent::ConfigExported(Ok("tenant:\n  name: Acme\n".to_owned())),
        &cx_at(2),
        &mut coverage,
    );
    assert!(matches!(
        effects.as_slice(),
        [InitEffect::WriteConfig { .. }]
    ));
    let (state, effects) = step::<Init>(
        state.as_ref(),
        InitEvent::Written(Ok(())),
        &cx_at(2),
        &mut coverage,
    );
    assert!(matches!(
        effects.as_slice(),
        [InitEffect::RemovePending { .. }]
    ));
    assert!(matches!(state, Some(InitState::Done)));
}

#[test]
fn init_waits_recreate_after_expiry_and_resume_reuses_the_tenant_id() {
    let mut coverage = Coverage::new::<Init>();
    let cx = cx_at(0);
    let (state, _) = step::<Init>(
        None,
        InitEvent::Begin {
            context: init_context(Some("Acme")),
        },
        &cx,
        &mut coverage,
    );
    let (state, _) = step::<Init>(
        state.as_ref(),
        InitEvent::PathsChecked {
            config_exists: false,
            config_tenant: None,
            pending: None,
        },
        &cx,
        &mut coverage,
    );
    let (state, _) = step::<Init>(
        state.as_ref(),
        InitEvent::HealthChecked(Ok(health())),
        &cx,
        &mut coverage,
    );
    let (state, _) = step::<Init>(
        state.as_ref(),
        InitEvent::SessionChecked(Ok(None)),
        &cx,
        &mut coverage,
    );
    let (state, _) = finish_signin(state.expect("signing in"), &mut coverage, &cx);
    let (state, _) = step::<Init>(
        state.as_ref(),
        InitEvent::PendingWritten(Ok(())),
        &cx,
        &mut coverage,
    );
    let state = state.expect("creating");
    let pending_id = match &state {
        InitState::Creating { pending, .. } => pending.tenant_id.clone(),
        _ => panic!("expected creating"),
    };
    let (state, _) = step::<Init>(
        Some(&state),
        InitEvent::TenantCreated(Ok(mttx_api::CreateTenantResponse::AwaitingApproval {
            tenant_id: pending_id.clone(),
            approve_url: "https://mdm.example/approve".to_owned(),
            expires_at: timestamp(10),
        })),
        &cx,
        &mut coverage,
    );
    let (state, _) = step::<Init>(
        state.as_ref(),
        InitEvent::Polled(Err(api_failure(GetTenantError::TenantNotFound {
            detail: "not yet".to_owned(),
        }))),
        &cx,
        &mut coverage,
    );
    let (state, effects) = step::<Init>(state.as_ref(), InitEvent::Due, &cx_at(10), &mut coverage);
    assert!(
        matches!(effects.as_slice(), [InitEffect::CreateTenant { tenant_id, .. }] if *tenant_id == pending_id)
    );
    assert!(matches!(state, Some(InitState::Creating { .. })));

    let mut coverage = Coverage::new::<Init>();
    let mut p = pending();
    p.tenant_id = pending_id.clone();
    let (state, _) = step::<Init>(
        None,
        InitEvent::Begin {
            context: init_context(None),
        },
        &cx,
        &mut coverage,
    );
    let (state, effects) = step::<Init>(
        state.as_ref(),
        InitEvent::PathsChecked {
            config_exists: false,
            config_tenant: None,
            pending: Some(p.clone()),
        },
        &cx,
        &mut coverage,
    );
    assert!(matches!(
        effects.as_slice(),
        [InitEffect::CheckSession { .. }]
    ));
    let (state, effects) = step::<Init>(
        state.as_ref(),
        InitEvent::SessionChecked(Ok(Some(session("server", "subject-1")))),
        &cx,
        &mut coverage,
    );
    assert!(matches!(
        effects.as_slice(),
        [InitEffect::CreateTenant { tenant_id, name, .. }] if *tenant_id == pending_id && name == "Acme"
    ));
    assert!(matches!(state, Some(InitState::Creating { .. })));
}

#[test]
fn init_reports_config_already_done_and_wrong_identity() {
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
    let p = pending();
    let (state, effects) = step::<Init>(
        state.as_ref(),
        InitEvent::PathsChecked {
            config_exists: true,
            config_tenant: Some(p.tenant_id.clone()),
            pending: Some(p.clone()),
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

    let mut coverage = Coverage::new::<Init>();
    let (state, _) = step::<Init>(
        None,
        InitEvent::Begin {
            context: init_context(None),
        },
        &cx,
        &mut coverage,
    );
    let (state, _) = step::<Init>(
        state.as_ref(),
        InitEvent::PathsChecked {
            config_exists: false,
            config_tenant: None,
            pending: Some(p.clone()),
        },
        &cx,
        &mut coverage,
    );
    let (state, effects) = step::<Init>(
        state.as_ref(),
        InitEvent::SessionChecked(Ok(Some(session("server", "someone-else")))),
        &cx,
        &mut coverage,
    );
    assert!(matches!(
        effects.as_slice(),
        [InitEffect::ReportWrongIdentity { .. }]
    ));
    assert!(matches!(state, Some(InitState::WrongIdentity { .. })));
    let (state, effects) = step::<Init>(state.as_ref(), InitEvent::Continue, &cx, &mut coverage);
    assert!(matches!(
        effects.as_slice(),
        [InitEffect::SignIn(SignInEffect::CreateKey)]
    ));
    assert!(matches!(state, Some(InitState::SigningIn { .. })));
}

#[test]
fn init_asks_for_a_name_when_not_given() {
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
    let (state, _) = step::<Init>(
        state.as_ref(),
        InitEvent::PathsChecked {
            config_exists: false,
            config_tenant: None,
            pending: None,
        },
        &cx,
        &mut coverage,
    );
    let (state, _) = step::<Init>(
        state.as_ref(),
        InitEvent::HealthChecked(Ok(health())),
        &cx,
        &mut coverage,
    );
    let (state, _) = step::<Init>(
        state.as_ref(),
        InitEvent::SessionChecked(Ok(None)),
        &cx,
        &mut coverage,
    );
    let (state, effects) = finish_signin(state.expect("signing in"), &mut coverage, &cx);
    assert!(matches!(effects.as_slice(), [InitEffect::PromptName]));
    assert!(matches!(state, Some(InitState::AskingName { .. })));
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
        [InitEffect::WritePending { .. }]
    ));
    assert!(matches!(state, Some(InitState::Reserving { .. })));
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
