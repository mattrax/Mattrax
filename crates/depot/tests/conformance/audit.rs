//! The audit log on every backend: compiled filters agree with `AuditFilter::matches`,
//! pages neither overlap nor skip, and retention, session markers and tenant purge hold.

use mttx_depot::AuditCursor;
use mttx_domain::Actor;
use mttx_domain::audit::query::{KindPattern, Pattern, Term, parse};
use mttx_domain::audit::{
    AuditActor, AuditData, AuditEvent, AuditFilter, AuditKind, CommandStatus, Credential,
    IpAddress, IpNet, Location, Outcome, OutcomeKind, RequestOrigin, SessionHint, SystemTask,
};
use mttx_domain::{
    AuditEventId, CommandId, DeploymentId, DeviceActionType, DeviceId, DevicePlatform, Email,
    SecretName,
};
use tear_pbt::gens::{self, Arbitrary};
use tear_pbt::{prop_assert_eq, property_async};

use super::*;

const T0: i64 = 1_800_000_000;
const TIMES: [i64; 4] = [T0, T0, T0 + 1, T0 + 60];
const DEVICES: [&str; 3] = ["dev-a", "dev-b", "dev-c"];
const DEPLOYMENTS: [&str; 2] = ["dep-a", "dep-b"];
const COMMANDS: [&str; 2] = ["cmd-a", "cmd-b"];
const SECRETS: [&str; 3] = ["db-pass", "api-key", "x-1"];
const SUBJECTS: [&str; 6] = ["alice", "Alice", "a%b", "a_b", "a!b", "bob"];
const EMAILS: [&str; 6] = [
    "alice@acme.test",
    "ALICE@acme.test",
    "bob@acme.test",
    "x%y@acme.test",
    "a_b@acme.test",
    "é@acme.test",
];
const PROVIDERS: [&str; 3] = ["oidc:idp", "mattrax", "Idp"];
const ADDRESSES: [&str; 6] = [
    "10.1.2.3",
    "10.200.0.1",
    "192.168.1.9",
    "2001:db8::1",
    "::ffff:10.1.2.3",
    "2001:db9::4",
];
const COUNTRIES: [&str; 3] = ["AU", "au", "US"];
const KIND_PREFIXES: [&str; 6] = [
    "device.",
    "device.s",
    "deployment.",
    "d",
    "%",
    "device_action.",
];
const EMAIL_PATTERNS: [&str; 8] = [
    "*@acme.test",
    "alice*",
    "*_*",
    "*%*",
    "a*b",
    "*",
    "x%y@*",
    "ALICE@ACME.TEST",
];
const TEXTS: [&str; 7] = ["alice", "%", "_", "device", "é", "", "DEVICE"];
const NETS: [&str; 4] = ["10.0.0.0/8", "10.1.2.3", "2001:db8::/32", "0.0.0.0/0"];

fn pick<T: Copy>(values: &[T], index: u8) -> T {
    values[usize::from(index) % values.len()]
}

fn time(index: u8) -> Timestamp {
    let seconds = pick(&TIMES, index);
    Timestamp::from_unix_timestamp(seconds).expect("within range")
}

fn platform(index: u8) -> DevicePlatform {
    pick(&[DevicePlatform::Android, DevicePlatform::Apple], index)
}

/// A generated event: small indices into the pools above, so filters built from the same pools hit.
#[derive(tear_pbt::Arbitrary, Clone, Debug)]
struct EventSpec {
    tenant: u8,
    at: u8,
    actor: u8,
    subject: u8,
    email: u8,
    provider: u8,
    credential: u8,
    device: u8,
    platform: u8,
    deployment: u8,
    command: u8,
    secret: u8,
    address: u8,
    origin: u8,
    country: u8,
    data: u8,
    outcome: u8,
}

/// A generated term: a field and a pool index.
#[derive(tear_pbt::Arbitrary, Clone, Debug)]
struct TermSpec {
    field: u8,
    value: u8,
    negate: bool,
}

fn event_of(spec: &EventSpec, tenants: &[TenantId; 2]) -> AuditEvent {
    let tenant = tenants[usize::from(spec.tenant % 2)].clone();
    let device = DeviceId::from_label(pick(&DEVICES, spec.device));
    let actor = match spec.actor % 5 {
        0..=2 => AuditActor::Identity {
            provider: pick(&PROVIDERS, spec.provider).to_owned(),
            subject: pick(&SUBJECTS, spec.subject).to_owned(),
            email: (spec.email % 7 != 6)
                .then(|| Email::parse(pick(&EMAILS, spec.email)).expect("test email")),
            credential: pick(&Credential::ALL, spec.credential),
            session: None,
        },
        3 => AuditActor::Device {
            device: device.clone(),
            platform: platform(spec.platform),
        },
        _ => AuditActor::System {
            task: pick(&SystemTask::ALL, spec.device),
        },
    };
    let origin = (spec.origin % 4 != 0).then(|| RequestOrigin {
        ip: IpAddress::parse(pick(&ADDRESSES, spec.address)).expect("test address"),
        user_agent: None,
        location: (spec.origin % 4 != 1).then(|| Location {
            country: (spec.country % 5 != 4).then(|| pick(&COUNTRIES, spec.country).to_owned()),
            region: None,
            city: None,
        }),
    });
    let outcome = match spec.outcome % 3 {
        0 => Outcome::Success,
        1 => Outcome::Failure {
            code: "E1".to_owned(),
            message: "failed".to_owned(),
        },
        _ => Outcome::Denied {
            reason: "no access".to_owned(),
        },
    };
    let command = CommandId::from_label(pick(&COMMANDS, spec.command));
    let data = match spec.data % 9 {
        0 => AuditData::DeviceEnrolled {
            device,
            platform: platform(spec.platform),
            user: None,
        },
        1 => AuditData::DeviceUnenrolled {
            device,
            platform: platform(spec.platform),
            reason: None,
        },
        2 => AuditData::DeviceSync {
            device,
            platform: platform(spec.platform),
            applied: 0,
            failures: Vec::new(),
            facts: Vec::new(),
        },
        3 => AuditData::DeviceCommandResult {
            device,
            command,
            request_type: None,
            status: CommandStatus::from("Acknowledged".to_owned()),
            errors: Vec::new(),
        },
        4 => AuditData::DeviceActionCreated {
            device,
            action: command,
            action_type: DeviceActionType::Sync,
        },
        5 => AuditData::DeploymentCommitted {
            deployment: DeploymentId::from_label(pick(&DEPLOYMENTS, spec.deployment)),
        },
        6 => AuditData::SecretDeleted {
            name: SecretName::parse(pick(&SECRETS, spec.secret)).expect("test secret"),
        },
        7 => AuditData::AuthAccessDenied {
            permission: None,
            path: "/devices".to_owned(),
        },
        _ => AuditData::AuthSignedIn {
            provider: pick(&PROVIDERS, spec.provider).to_owned(),
        },
    };
    AuditEvent::new(
        new_id::<AuditEventId>(),
        tenant,
        time(spec.at),
        actor,
        origin,
        outcome,
        data,
    )
}

fn term_of(spec: &TermSpec) -> Term {
    let value = spec.value;
    match spec.field % 19 {
        0 => Term::Kind(KindPattern::Exact(pick(AuditKind::ALL, value))),
        1 => Term::Kind(KindPattern::Prefix(pick(&KIND_PREFIXES, value).to_owned())),
        2 => Term::Outcome(pick(&OutcomeKind::ALL, value)),
        3 => Term::Actor(pick(&SUBJECTS, value).to_owned()),
        4 => Term::ActorProvider(pick(&PROVIDERS, value).to_owned()),
        5 => Term::ActorSubject(pick(&SUBJECTS, value).to_owned()),
        6 => Term::ActorEmail(Pattern::parse(pick(&EMAIL_PATTERNS, value)).expect("pattern")),
        7 => Term::ActorKind(pick(&mttx_domain::audit::ActorKind::ALL, value)),
        8 => Term::Credential(pick(&Credential::ALL, value)),
        9 => Term::Device(DeviceId::from_label(pick(&DEVICES, value))),
        10 => Term::Platform(platform(value)),
        11 => Term::Deployment(DeploymentId::from_label(pick(&DEPLOYMENTS, value))),
        12 => Term::Command(CommandId::from_label(pick(&COMMANDS, value))),
        13 => Term::Secret(SecretName::parse(pick(&SECRETS, value)).expect("test secret")),
        14 => Term::Ip(IpNet::parse(pick(&NETS, value)).expect("test range")),
        15 => Term::Country(pick(&COUNTRIES, value).to_owned()),
        16 => Term::After(time(value)),
        17 => Term::Before(time(value)),
        _ => Term::Text(pick(&TEXTS, value).to_owned()),
    }
}

/// Combines the terms in one of several shapes, so NOT, AND and OR nest over the same terms.
fn build_filter(shape: u8, terms: &[TermSpec]) -> AuditFilter {
    let parts: Vec<AuditFilter> = terms
        .iter()
        .map(|spec| {
            let term = AuditFilter::Term(term_of(spec));
            if spec.negate {
                AuditFilter::Not(Box::new(term))
            } else {
                term
            }
        })
        .collect();
    match shape % 5 {
        0 => AuditFilter::And(parts),
        1 => AuditFilter::Or(parts),
        2 => AuditFilter::Not(Box::new(AuditFilter::And(parts))),
        3 => {
            let mut first = parts;
            let second = first.split_off(first.len() / 2);
            AuditFilter::Or(vec![AuditFilter::And(first), AuditFilter::And(second)])
        }
        _ => AuditFilter::And(vec![
            AuditFilter::Or(parts.clone()),
            AuditFilter::Not(Box::new(AuditFilter::And(parts))),
        ]),
    }
}

/// Every event of `tenant` that `filter` returns, by walking the pages and round-tripping each cursor.
async fn list_all(
    depot: &Depot,
    tenant: &TenantId,
    filter: &AuditFilter,
    limit: u32,
) -> Vec<AuditEvent> {
    let mut listed = Vec::new();
    let mut cursor = None;
    for _ in 0..10_000 {
        let page = ok(depot.audit_list(tenant, filter, cursor.take(), limit).await);
        listed.extend(page.items);
        let Some(next) = page.next else {
            return listed;
        };
        cursor = Some(ok(AuditCursor::decode(&next.encode())));
    }
    panic!("audit list did not end");
}

async fn check_trial(
    depot: &Depot,
    events: Vec<EventSpec>,
    terms: Vec<TermSpec>,
    shape: u8,
    page: u8,
) {
    let tenants = [
        create_test_tenant(depot, "Audit A").await,
        create_test_tenant(depot, "Audit B").await,
    ];
    let mut stored = Vec::with_capacity(events.len());
    for tenant in &tenants {
        stored.extend(list_all(depot, tenant, &AuditFilter::All, 500).await);
    }
    for spec in &events {
        let event = event_of(spec, &tenants);
        ok(depot.audit_append(&event).await);
        stored.push(event);
    }
    let filter = build_filter(shape, &terms);
    let limit = 1 + u32::from(page % 4);
    for tenant in &tenants {
        let mut expected: Vec<AuditEvent> = stored
            .iter()
            .filter(|event| event.tenant == *tenant && filter.matches(event))
            .cloned()
            .collect();
        expected.sort_by(|left, right| (right.at, &right.id).cmp(&(left.at, &left.id)));
        let listed = list_all(depot, tenant, &filter, limit).await;
        prop_assert_eq!(listed, expected);
    }
}

async fn filters_agree_with_the_reference(depot: &Depot) {
    let depot = depot.clone();
    property_async(
        (
            gens::vec(EventSpec::arbitrary(), 0..=20),
            gens::vec(TermSpec::arbitrary(), 1..=4),
            u8::arbitrary(),
            u8::arbitrary(),
        ),
        move |_cx, (events, terms, shape, page)| {
            let depot = depot.clone();
            async move { check_trial(&depot, events, terms, shape, page).await }
        },
    )
    .check_async()
    .await;
}

fn identity(
    provider: &str,
    subject: &str,
    email: Option<&str>,
    credential: Credential,
) -> AuditActor {
    AuditActor::Identity {
        provider: provider.to_owned(),
        subject: subject.to_owned(),
        email: email.map(|email| Email::parse(email).expect("test email")),
        credential,
        session: None,
    }
}

fn origin(ip: &str, country: Option<&str>) -> Option<RequestOrigin> {
    Some(RequestOrigin {
        ip: IpAddress::parse(ip).expect("test address"),
        user_agent: None,
        location: country.map(|country| Location {
            country: Some(country.to_owned()),
            region: None,
            city: None,
        }),
    })
}

fn event(
    tenant: &TenantId,
    at: i64,
    actor: AuditActor,
    origin: Option<RequestOrigin>,
    outcome: Outcome,
    data: AuditData,
) -> AuditEvent {
    AuditEvent::new(
        new_id::<AuditEventId>(),
        tenant.clone(),
        Timestamp::from_unix_timestamp(at).expect("within range"),
        actor,
        origin,
        outcome,
        data,
    )
}

/// A fixed set of events that covers the tricky cases: LIKE wildcards in names, case folding,
/// missing columns, IPv4 and mapped IPv6 addresses, and a second tenant that must not leak in.
fn corpus(tenant: &TenantId, other: &TenantId) -> Vec<AuditEvent> {
    let device_a = DeviceId::from_label("dev-a");
    let device_b = DeviceId::from_label("dev-b");
    let command = CommandId::from_label("cmd-a");
    vec![
        event(
            tenant,
            T0,
            identity(
                "oidc:idp",
                "alice",
                Some("alice@acme.test"),
                Credential::Dpop,
            ),
            origin("10.1.2.3", Some("AU")),
            Outcome::Success,
            AuditData::DeviceEnrolled {
                device: device_a.clone(),
                platform: DevicePlatform::Apple,
                user: None,
            },
        ),
        event(
            tenant,
            T0,
            identity("oidc:idp", "a%b", Some("x%y@acme.test"), Credential::Cookie),
            origin("2001:db8::1", None),
            Outcome::Denied {
                reason: "no".to_owned(),
            },
            AuditData::AuthAccessDenied {
                permission: Some("devices:manage".to_owned()),
                path: "/x".to_owned(),
            },
        ),
        event(
            tenant,
            T0,
            identity("mattrax", "a_b", None, Credential::Bearer),
            None,
            Outcome::Failure {
                code: "E".to_owned(),
                message: "m".to_owned(),
            },
            AuditData::AuthSignInFailed {
                provider: "mattrax".to_owned(),
                reason: "r".to_owned(),
            },
        ),
        event(
            tenant,
            T0 + 60,
            AuditActor::Device {
                device: device_b.clone(),
                platform: DevicePlatform::Android,
            },
            origin("192.168.1.9", Some("US")),
            Outcome::Success,
            AuditData::DeviceSync {
                device: device_a.clone(),
                platform: DevicePlatform::Android,
                applied: 1,
                failures: Vec::new(),
                facts: Vec::new(),
            },
        ),
        event(
            tenant,
            T0,
            AuditActor::System {
                task: SystemTask::ALL[0],
            },
            None,
            Outcome::Success,
            AuditData::SecretDeleted {
                name: SecretName::parse("db-pass").expect("secret"),
            },
        ),
        event(
            tenant,
            T0 + 120,
            identity(
                "oidc:idp",
                "ALICE",
                Some("ALICE@acme.test"),
                Credential::MattraxToken,
            ),
            origin("::ffff:10.1.2.3", Some("au")),
            Outcome::Success,
            AuditData::DeviceActionCreated {
                device: device_a,
                action: command,
                action_type: DeviceActionType::Sync,
            },
        ),
        event(
            tenant,
            T0 + 120,
            identity("oidc:idp", "bob", Some("bob@acme.test"), Credential::Cookie),
            origin("10.200.0.1", None),
            Outcome::Success,
            AuditData::DeploymentCommitted {
                deployment: DeploymentId::from_label("dep-a"),
            },
        ),
        event(
            other,
            T0,
            identity(
                "oidc:idp",
                "alice",
                Some("alice@acme.test"),
                Credential::Dpop,
            ),
            origin("10.1.2.3", Some("AU")),
            Outcome::Success,
            AuditData::DeviceEnrolled {
                device: device_b,
                platform: DevicePlatform::Apple,
                user: None,
            },
        ),
    ]
}

/// Queries over the corpus, with how many events of tenant A each should return.
fn queries(device_a: &DeviceId, device_b: &DeviceId) -> Vec<(String, usize)> {
    let at = |seconds: i64| {
        Timestamp::from_unix_timestamp(seconds)
            .expect("time")
            .to_string()
    };
    vec![
        ("ip:10.0.0.0/8".to_owned(), 3),
        ("-ip:10.0.0.0/8".to_owned(), 4),
        ("ip:2001:db8::/32".to_owned(), 1),
        ("actor.email:*%*".to_owned(), 1),
        ("actor:a_b".to_owned(), 1),
        ("actor.subject:\"a%b\"".to_owned(), 1),
        ("actor.subject:ALICE".to_owned(), 1),
        ("actor.subject:alice".to_owned(), 1),
        ("actor:ALICE".to_owned(), 2),
        ("-actor.email:*@acme.test".to_owned(), 3),
        ("country:au".to_owned(), 2),
        ("kind:device.*".to_owned(), 2),
        ("-kind:device.*".to_owned(), 5),
        ("platform:apple".to_owned(), 1),
        (format!("device:{device_a}"), 3),
        (format!("device:{device_b}"), 1),
        ("credential:dpop".to_owned(), 1),
        ("-credential:dpop".to_owned(), 6),
        ("secret:db-pass".to_owned(), 1),
        (
            format!("deployment:{}", DeploymentId::from_label("dep-a")),
            1,
        ),
        (format!("after:{}", at(T0 + 60)), 3),
        (format!("before:{}", at(T0)), 4),
    ]
}

async fn queries_agree_with_the_reference(depot: &Depot) {
    let tenant = create_test_tenant(depot, "Corpus A").await;
    let other = create_test_tenant(depot, "Corpus B").await;
    let mut stored = list_all(depot, &tenant, &AuditFilter::All, 500).await;
    stored.extend(list_all(depot, &other, &AuditFilter::All, 500).await);
    let events = corpus(&tenant, &other);
    for event in &events {
        ok(depot.audit_append(event).await);
    }
    stored.extend(events.iter().cloned());
    let device_a = DeviceId::from_label("dev-a");
    let device_b = DeviceId::from_label("dev-b");
    for (query, expected_count) in queries(&device_a, &device_b) {
        let filter = ok(parse(&query, test_now()));
        let corpus_matches = events
            .iter()
            .filter(|event| event.tenant == tenant && filter.matches(event))
            .count();
        assert_eq!(
            corpus_matches, expected_count,
            "reference count for {query}"
        );
        let mut expected: Vec<AuditEvent> = stored
            .iter()
            .filter(|event| event.tenant == tenant && filter.matches(event))
            .cloned()
            .collect();
        expected.sort_by(|left, right| (right.at, &right.id).cmp(&(left.at, &left.id)));
        let listed = list_all(depot, &tenant, &filter, 2).await;
        assert_eq!(listed, expected, "stored events for {query}");
    }
}

async fn list_clamps_the_page_size(depot: &Depot) {
    let tenant = create_test_tenant(depot, "Clamp").await;
    let baseline = list_all(depot, &tenant, &AuditFilter::All, 500).await.len();
    for _ in 0..3 {
        ok(depot
            .audit_append(&event(
                &tenant,
                T0,
                AuditActor::System {
                    task: SystemTask::ALL[0],
                },
                None,
                Outcome::Success,
                AuditData::TenantDeleted {},
            ))
            .await);
    }
    let page = ok(depot.audit_list(&tenant, &AuditFilter::All, None, 0).await);
    assert_eq!(page.items.len(), 1);
    assert!(page.next.is_some());
    let everything = ok(depot
        .audit_list(&tenant, &AuditFilter::All, None, 10_000)
        .await);
    assert_eq!(everything.items.len(), baseline + 3);
    assert!(everything.next.is_none());
}

async fn get_is_scoped_to_the_tenant(depot: &Depot) {
    let tenant = create_test_tenant(depot, "Get A").await;
    let other = create_test_tenant(depot, "Get B").await;
    let stored = event(
        &tenant,
        T0,
        AuditActor::System {
            task: SystemTask::ALL[0],
        },
        None,
        Outcome::Success,
        AuditData::TenantDeleted {},
    );
    ok(depot.audit_append(&stored).await);
    assert_eq!(
        ok(depot.audit_get(&tenant, &stored.id).await),
        Some(stored.clone())
    );
    assert_eq!(ok(depot.audit_get(&other, &stored.id).await), None);
}

async fn since_is_ascending_and_inclusive(depot: &Depot) {
    let tenant = create_test_tenant(depot, "Since").await;
    let before = event(
        &tenant,
        T0 - 1,
        AuditActor::System {
            task: SystemTask::ALL[0],
        },
        None,
        Outcome::Success,
        AuditData::TenantDeleted {},
    );
    let mut stored = vec![before];
    for at in [T0, T0, T0 + 1, T0 + 2] {
        stored.push(event(
            &tenant,
            at,
            AuditActor::System {
                task: SystemTask::ALL[0],
            },
            None,
            Outcome::Success,
            AuditData::TenantDeleted {},
        ));
    }
    for event in &stored {
        ok(depot.audit_append(event).await);
    }
    let from = Timestamp::from_unix_timestamp(T0).expect("time");
    let mut expected: Vec<AuditEvent> = stored
        .iter()
        .filter(|event| event.at >= from)
        .cloned()
        .collect();
    expected.sort_by(|left, right| (left.at, &left.id).cmp(&(right.at, &right.id)));
    let got = ok(depot
        .audit_since(&tenant, &AuditFilter::All, from, None, 100)
        .await);
    assert_eq!(got, expected);
    assert_eq!(got.len(), 4);
    assert_eq!(got[0].at, from);
}

fn session_used(tenant: &TenantId, hint: &SessionHint, at: Timestamp) -> AuditEvent {
    AuditEvent::new(
        new_id::<AuditEventId>(),
        tenant.clone(),
        at,
        AuditActor::identity(&test_actor(), Credential::Cookie, Some(hint.clone())),
        None,
        Outcome::Success,
        AuditData::AuthSessionUsed {},
    )
}

fn test_actor() -> Actor {
    Actor {
        provider: "oidc:test".to_owned(),
        subject: "ada".to_owned(),
        email: None,
    }
}

async fn events_of(depot: &Depot, tenant: &TenantId, kind: AuditKind) -> Vec<AuditEvent> {
    ok(depot.audit_list(tenant, &AuditFilter::All, None, 500).await)
        .items
        .into_iter()
        .filter(|event| event.data.kind() == kind)
        .collect()
}

async fn session_first_use_is_true_once_per_tenant(depot: &Depot) {
    let tenant = create_test_tenant(depot, "Session A").await;
    let other = create_test_tenant(depot, "Session B").await;
    let hint = SessionHint::from_session_hash(&new_id::<TenantId>().to_string());
    let now = test_now();
    assert!(ok(depot
        .audit_session_first_use(&hint, &session_used(&tenant, &hint, now))
        .await));
    assert!(!ok(depot
        .audit_session_first_use(&hint, &session_used(&tenant, &hint, now))
        .await));
    assert!(ok(depot
        .audit_session_first_use(&hint, &session_used(&other, &hint, now))
        .await));
    assert_eq!(
        events_of(depot, &tenant, AuditKind::AuthSessionUsed)
            .await
            .len(),
        1
    );
    assert_eq!(
        events_of(depot, &other, AuditKind::AuthSessionUsed)
            .await
            .len(),
        1
    );
}

async fn ephemeral_revocation_records_once_while_live(depot: &Depot) {
    let tenant = create_test_tenant(depot, "Revoke A").await;
    let now = test_now();
    let key = new_id::<TenantId>().to_string();
    let kind = "revoke-test";
    assert!(ok(depot
        .ephemeral_put(
            kind,
            &key,
            Expect::Absent,
            Some((b"session", now.add_seconds(600))),
            now
        )
        .await));
    let revoked = AuditEvent::new(
        new_id::<AuditEventId>(),
        tenant.clone(),
        now,
        AuditActor::identity(&test_actor(), Credential::Cookie, None),
        None,
        Outcome::Success,
        AuditData::AuthSessionRevoked {},
    );
    let expired = now.add_seconds(601);
    assert!(!ok(depot
        .ephemeral_delete_recorded(kind, &key, expired, Some(&revoked))
        .await));
    assert!(
        events_of(depot, &tenant, AuditKind::AuthSessionRevoked)
            .await
            .is_empty()
    );
    assert!(ok(depot
        .ephemeral_delete_recorded(kind, &key, now, Some(&revoked))
        .await));
    assert_eq!(
        events_of(depot, &tenant, AuditKind::AuthSessionRevoked)
            .await
            .len(),
        1
    );
    assert!(!ok(depot
        .ephemeral_delete_recorded(kind, &key, now, Some(&revoked))
        .await));
    assert_eq!(
        events_of(depot, &tenant, AuditKind::AuthSessionRevoked)
            .await
            .len(),
        1
    );
}

async fn set_retention(depot: &Depot, tenant: &TenantId, days: i64) {
    ok(
        mttx_sql::query("UPDATE tenants SET audit_retention_days = ? WHERE id = ?")
            .bind(days)
            .bind(tenant)
            .execute(depot.pool())
            .await,
    );
}

async fn retention_is_kept_per_tenant(depot: &Depot) {
    let now = test_now();
    let short = create_test_tenant(depot, "Short").await;
    let long = create_test_tenant(depot, "Long").await;
    set_retention(depot, &short, 1).await;
    let old = now.add_days(-2);
    let young = now.add_seconds(-43_200);
    for tenant in [&short, &long] {
        for at in [old, young] {
            ok(depot
                .audit_append(&AuditEvent::new(
                    new_id::<AuditEventId>(),
                    tenant.clone(),
                    at,
                    AuditActor::System {
                        task: SystemTask::ALL[0],
                    },
                    None,
                    Outcome::Success,
                    AuditData::TenantDeleted {},
                ))
                .await);
        }
    }
    let hint = SessionHint::from_session_hash(&new_id::<TenantId>().to_string());
    assert!(ok(depot
        .audit_session_first_use(&hint, &session_used(&short, &hint, old))
        .await));
    assert!(ok(depot
        .audit_session_first_use(&hint, &session_used(&long, &hint, old))
        .await));

    let purged = ok(depot.audit_purge_expired(&purge_grant(), now, 10_000).await);
    assert!(purged >= 2, "purged {purged}");
    let short_left = ok(depot.audit_list(&short, &AuditFilter::All, None, 100).await);
    assert!(short_left.items.iter().any(|event| event.at == young));
    assert!(short_left.items.iter().all(|event| event.at != old));
    let long_left = ok(depot.audit_list(&long, &AuditFilter::All, None, 100).await);
    assert!(long_left.items.iter().any(|event| event.at == old));
    assert!(long_left.items.iter().any(|event| event.at == young));
    assert!(ok(depot
        .audit_session_first_use(&hint, &session_used(&short, &hint, now))
        .await));
    assert!(!ok(depot
        .audit_session_first_use(&hint, &session_used(&long, &hint, now))
        .await));
}

async fn activation_sets_the_retention(depot: &Depot) {
    let owner = email("retention");
    let tenant = new_id::<TenantId>();
    create_tenant(depot, &tenant, "Retention", &owner).await;
    let created = expect!(depot.deployment_create(&grant_as::<DeploymentsWrite>(&tenant, &account(&owner)), deployment_of(sha("retention-2"))), DeploymentCreate::Created(deployment) => deployment);
    expect!(depot.deployment_approve(&grant_as::<DeploymentsApprove>(&tenant, &account(&owner)), created.id, ActivationPlan {
            force: true,
            domain: None,
            management_host: None,
            warnings: Vec::new(),
            audit_retention_days: 30,
            verified_domain: false,
        }), DeploymentApprove::Approved(_) => ());
    let (days,): (i64,) = ok(mttx_sql::query(
        "SELECT audit_retention_days FROM tenants WHERE id = ?",
    )
    .bind(&tenant)
    .fetch_one(depot.pool())
    .await);
    assert_eq!(days, 30);
}

async fn tenant_purge_removes_its_events(depot: &Depot) {
    let tenant = create_test_tenant(depot, "Purged").await;
    ok(depot
        .audit_append(&event(
            &tenant,
            T0,
            AuditActor::System {
                task: SystemTask::ALL[0],
            },
            None,
            Outcome::Success,
            AuditData::TenantDeleted {},
        ))
        .await);
    let now = test_now();
    let later = now.add_days(31);
    ok(ok(depot
        .tenant_delete(&grant_as::<TenantsWrite>(&tenant, &default_actor()), now)
        .await));
    ok(ok(depot
        .tenant_purge_begin(&system_grant::<Purge>(&tenant), later)
        .await));
    assert_eq!(
        ok(depot
            .tenant_purge_finish(&system_grant::<Purge>(&tenant), later)
            .await),
        Ok(None)
    );
    let (rows,): (i64,) = ok(mttx_sql::query(
        "SELECT COUNT(*) FROM audit_events WHERE tenant_id = ?",
    )
    .bind(&tenant)
    .fetch_one(depot.pool())
    .await);
    assert_eq!(rows, 0);
}

/// Values longer than the query grammar's 2048-byte limit are filtered with the same terms the
/// parser would build. The subject shares its first 191 characters with a near miss, which the
/// prefix index cannot tell apart; a padded subject checks that equality is exact.
async fn long_and_padded_actor_values_are_exact(depot: &Depot) {
    let tenant = create_test_tenant(depot, "Long values").await;
    let subject = format!("{}-end", "ab".repeat(2048));
    let email = format!("{}@acme.test", "e".repeat(4086));
    let near_subject = format!("{}-END", "ab".repeat(2048));
    let padded = "trail ";
    let long = actor_event(&tenant, &subject, Some(&email));
    let near = actor_event(&tenant, &near_subject, None);
    let spaced = actor_event(&tenant, padded, None);
    for stored in [&long, &near, &spaced] {
        ok(depot.audit_append(stored).await);
    }
    assert_eq!(subject.len(), 4100);
    assert_eq!(email.len(), 4096);
    let cases = [
        (Term::ActorSubject(subject.clone()), vec![long.clone()]),
        (Term::ActorSubject(near_subject), vec![near.clone()]),
        (Term::ActorSubject("trail".to_owned()), vec![]),
        (Term::ActorSubject(padded.to_owned()), vec![spaced]),
        (
            Term::Actor(subject.clone()),
            vec![long.clone(), near.clone()],
        ),
        (
            Term::ActorEmail(Pattern::parse(&email).expect("pattern")),
            vec![long.clone()],
        ),
    ];
    for (term, expected) in cases {
        let page = ok(depot
            .audit_list(&tenant, &AuditFilter::Term(term.clone()), None, 100)
            .await);
        assert_eq!(by_id(page.items), by_id(expected), "events for {term:?}");
    }
}

fn by_id(mut events: Vec<AuditEvent>) -> Vec<AuditEvent> {
    events.sort_by(|left, right| left.id.cmp(&right.id));
    events
}

fn actor_event(tenant: &TenantId, subject: &str, email: Option<&str>) -> AuditEvent {
    event(
        tenant,
        T0,
        AuditActor::Identity {
            provider: "oidc:idp".to_owned(),
            subject: subject.to_owned(),
            email: email.map(|email| Email::parse(email).expect("test email")),
            credential: Credential::Dpop,
            session: None,
        },
        None,
        Outcome::Success,
        AuditData::AuthSignedIn {
            provider: "oidc:idp".to_owned(),
        },
    )
}

pub(crate) async fn run(depot: &Depot) {
    filters_agree_with_the_reference(depot).await;
    queries_agree_with_the_reference(depot).await;
    list_clamps_the_page_size(depot).await;
    long_and_padded_actor_values_are_exact(depot).await;
    get_is_scoped_to_the_tenant(depot).await;
    since_is_ascending_and_inclusive(depot).await;
    since_pages_through_a_burst_at_one_time(depot).await;
    session_first_use_is_true_once_per_tenant(depot).await;
    ephemeral_revocation_records_once_while_live(depot).await;
    retention_is_kept_per_tenant(depot).await;
    activation_sets_the_retention(depot).await;
    tenant_purge_removes_its_events(depot).await;
}

async fn since_pages_through_a_burst_at_one_time(depot: &Depot) {
    const BURST: usize = 1200;
    let tenant = create_test_tenant(depot, "Burst").await;
    let actor = AuditActor::System {
        task: SystemTask::ALL[0],
    };
    let mut stored = Vec::new();
    for _ in 0..BURST {
        stored.push(event(
            &tenant,
            T0,
            actor.clone(),
            None,
            Outcome::Success,
            AuditData::TenantDeleted {},
        ));
    }
    stored.push(event(
        &tenant,
        T0 + 1,
        actor.clone(),
        None,
        Outcome::Success,
        AuditData::TenantDeleted {},
    ));
    for event in &stored {
        ok(depot.audit_append(event).await);
    }
    let from = Timestamp::from_unix_timestamp(T0).expect("time");
    let mut got: Vec<AuditEvent> = Vec::new();
    let mut after: Option<AuditCursor> = None;
    loop {
        let page = ok(depot
            .audit_since(&tenant, &AuditFilter::All, from, after.as_ref(), 500)
            .await);
        let full = page.len() == 500;
        let last = page.last().map(|event| AuditCursor {
            at: event.at,
            id: event.id.clone(),
        });
        got.extend(page);
        match last {
            Some(cursor) if full => after = Some(cursor),
            _ => break,
        }
    }
    let mut delivered: Vec<AuditEventId> = got.iter().map(|event| event.id.clone()).collect();
    let mut expected: Vec<AuditEventId> = stored.iter().map(|event| event.id.clone()).collect();
    delivered.sort();
    expected.sort();
    assert_eq!(delivered, expected);
}
