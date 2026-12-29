//! The audit log's SQL, as pure values: the row an event is stored as, and the
//! `WHERE` clause a filter compiles to. The engine binds these and runs them.
//!
//! The compiled clause agrees with [`AuditFilter::matches`] on every event. Each term is
//! wrapped so it is never NULL: a missing column is false, as it is in `matches`, so
//! `NOT` negates it correctly. Case-insensitive terms compare the `*_folded` columns,
//! which hold ASCII-lowercased text, so both backends fold the same way.

use mttx_domain::audit::query::{KindPattern, Pattern, Term};
use mttx_domain::audit::{AuditActor, AuditEvent, AuditFilter, Credential};
use mttx_sql::Value;

use crate::Error;

/// The columns of `audit_events`, in the order [`insert_values`] produces their values.
pub(crate) const INSERT_COLUMNS: &str = "tenant_id, id, at, kind, outcome, actor_kind, \
    actor_provider, actor_subject, actor_subject_folded, actor_email, actor_email_folded, \
    credential, actor_device_id, actor_platform, device_id, platform, deployment_id, \
    command_id, secret_name, ip, country, country_folded, summary, summary_folded, data";

/// The values of one event's row, in [`INSERT_COLUMNS`] order.
pub(crate) fn insert_values(event: &AuditEvent) -> Result<Vec<Value>, Error> {
    let subjects = event.data.subjects();
    let actor = ActorColumns::of(&event.actor);
    let country = event
        .origin
        .as_ref()
        .and_then(|origin| origin.location.as_ref())
        .and_then(|location| location.country.as_deref());
    Ok(vec![
        text(event.tenant.to_string()),
        text(event.id.to_string()),
        text(event.at.to_sql_text()),
        text(event.data.kind().as_str()),
        text(event.outcome.as_str()),
        text(event.actor.kind()),
        optional(actor.provider),
        optional(actor.subject.clone()),
        optional(actor.subject.as_deref().map(fold)),
        optional(actor.email.clone()),
        optional(actor.email.as_deref().map(fold)),
        optional(actor.credential.map(Credential::as_str)),
        optional(actor.device),
        optional(actor.platform),
        optional(subjects.device.map(|device| device.to_string())),
        optional(event.data.platform().map(|platform| platform.as_str())),
        optional(subjects.deployment.map(|deployment| deployment.to_string())),
        optional(subjects.command.map(|command| command.to_string())),
        optional(subjects.secret.map(|secret| secret.to_string())),
        event.origin.as_ref().map_or(Value::Null, |origin| {
            Value::Blob(origin.ip.to_bytes16().to_vec())
        }),
        optional(country),
        optional(country.map(fold)),
        text(event.summary.clone()),
        text(fold(&event.summary)),
        Value::Text(serde_json::to_string(event)?),
    ])
}

/// The identity or device columns an actor fills. Each kind of actor fills only its own.
#[derive(Default)]
struct ActorColumns<'a> {
    provider: Option<&'a str>,
    subject: Option<String>,
    email: Option<String>,
    credential: Option<Credential>,
    device: Option<String>,
    platform: Option<&'static str>,
}

impl<'a> ActorColumns<'a> {
    fn of(actor: &'a AuditActor) -> Self {
        match actor {
            AuditActor::Identity {
                provider,
                subject,
                email,
                credential,
                ..
            } => Self {
                provider: Some(provider.as_str()),
                subject: Some(subject.clone()),
                email: email.as_ref().map(|email| email.as_str().to_owned()),
                credential: Some(*credential),
                ..Self::default()
            },
            AuditActor::Device { device, platform } => Self {
                device: Some(device.to_string()),
                platform: Some(platform.as_str()),
                ..Self::default()
            },
            AuditActor::System { .. } => Self::default(),
        }
    }
}

/// The filter as a `WHERE` condition, and the values its `?` placeholders take, in order.
pub(crate) fn compile(filter: &AuditFilter) -> (String, Vec<Value>) {
    let mut sql = String::new();
    let mut params = Vec::new();
    write_filter(filter, &mut sql, &mut params);
    (sql, params)
}

fn write_filter(filter: &AuditFilter, sql: &mut String, params: &mut Vec<Value>) {
    match filter {
        AuditFilter::All => sql.push_str("(1 = 1)"),
        AuditFilter::And(filters) => write_joined(filters, " AND ", "(1 = 1)", sql, params),
        AuditFilter::Or(filters) => write_joined(filters, " OR ", "(1 = 0)", sql, params),
        AuditFilter::Not(inner) => {
            sql.push_str("NOT (");
            write_filter(inner, sql, params);
            sql.push(')');
        }
        AuditFilter::Term(term) => {
            let (condition, values) = term_condition(term);
            sql.push_str("COALESCE((");
            sql.push_str(&condition);
            sql.push_str("), 0)");
            params.extend(values);
        }
    }
}

fn write_joined(
    filters: &[AuditFilter],
    joiner: &str,
    empty: &str,
    sql: &mut String,
    params: &mut Vec<Value>,
) {
    if filters.is_empty() {
        sql.push_str(empty);
        return;
    }
    sql.push('(');
    for (index, filter) in filters.iter().enumerate() {
        if index > 0 {
            sql.push_str(joiner);
        }
        write_filter(filter, sql, params);
    }
    sql.push(')');
}

/// One term's condition. It is never NULL, so wrapping it with `COALESCE` gives a boolean.
fn term_condition(term: &Term) -> (String, Vec<Value>) {
    match term {
        Term::Kind(KindPattern::Exact(kind)) => equal("kind", kind.as_str()),
        Term::Kind(KindPattern::Prefix(prefix)) => (
            "SUBSTR(kind, 1, ?) = ?".to_owned(),
            vec![
                Value::Int(i64::try_from(prefix.chars().count()).unwrap_or(i64::MAX)),
                text(prefix.as_str()),
            ],
        ),
        Term::Outcome(outcome) => equal("outcome", outcome.as_str()),
        Term::Actor(value) => {
            let folded = fold(value);
            (
                "(actor_subject_folded = ? OR actor_email_folded = ?)".to_owned(),
                vec![text(folded.clone()), text(folded)],
            )
        }
        Term::ActorProvider(provider) => equal("actor_provider", provider),
        Term::ActorSubject(subject) => equal("actor_subject", subject),
        Term::ActorEmail(pattern) => like("actor_email_folded", &glob_like(pattern)),
        Term::ActorKind(kind) => equal("actor_kind", kind.as_str()),
        Term::Credential(credential) => equal("credential", credential.as_str()),
        Term::Device(device) => {
            let id = device.to_string();
            (
                "(device_id = ? OR actor_device_id = ?)".to_owned(),
                vec![text(id.clone()), text(id)],
            )
        }
        Term::Platform(platform) => (
            "(platform = ? OR actor_platform = ?)".to_owned(),
            vec![text(platform.as_str()), text(platform.as_str())],
        ),
        Term::Deployment(deployment) => equal("deployment_id", &deployment.to_string()),
        Term::Command(command) => equal("command_id", &command.to_string()),
        Term::Secret(name) => equal("secret_name", &name.to_string()),
        Term::Ip(net) => {
            let (first, last) = net.bounds16();
            (
                "(ip >= ? AND ip <= ?)".to_owned(),
                vec![Value::Blob(first.to_vec()), Value::Blob(last.to_vec())],
            )
        }
        Term::Country(country) => equal("country_folded", &fold(country)),
        Term::After(at) => ("at >= ?".to_owned(), vec![text(at.to_sql_text())]),
        Term::Before(at) => ("at <= ?".to_owned(), vec![text(at.to_sql_text())]),
        Term::Text(text_value) => like(
            "summary_folded",
            &format!("%{}%", escape_like(&fold(text_value))),
        ),
    }
}

fn equal(column: &str, value: &str) -> (String, Vec<Value>) {
    (format!("{column} = ?"), vec![text(value)])
}

fn like(column: &str, pattern: &str) -> (String, Vec<Value>) {
    (format!("{column} LIKE ? ESCAPE '!'"), vec![text(pattern)])
}

/// A glob as a `LIKE` pattern: `*` matches any run of characters, and the characters `LIKE`
/// treats specially are escaped. The glob folds ASCII case, as [`Pattern::matches`] does.
fn glob_like(pattern: &Pattern) -> String {
    let mut out = String::new();
    for character in fold(pattern.as_str()).chars() {
        match character {
            '*' => out.push('%'),
            '!' | '%' | '_' => {
                out.push('!');
                out.push(character);
            }
            other => out.push(other),
        }
    }
    out
}

/// Escapes `LIKE`'s wildcards in literal text, with `!` as the escape character.
fn escape_like(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for character in text.chars() {
        if matches!(character, '!' | '%' | '_') {
            out.push('!');
        }
        out.push(character);
    }
    out
}

/// The ASCII-lowercased text, which every case-insensitive comparison uses.
pub(crate) fn fold(value: &str) -> String {
    value.to_ascii_lowercase()
}

fn text(value: impl Into<String>) -> Value {
    Value::Text(value.into())
}

fn optional(value: Option<impl Into<String>>) -> Value {
    value.map_or(Value::Null, text)
}
