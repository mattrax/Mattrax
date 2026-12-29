//! mttx audit: list and read the tenant's audit log.

use futures_util::future::{Either, select};
use lexopt::prelude::*;
use mttx_api::{AuditQueryIssue, ListAuditEventsError, StreamAuditEventsError};
use mttx_client::{AuditStream, CallError};
use mttx_domain::audit::{AuditActor, AuditEvent, RequestOrigin};
use mttx_domain::{AuditEventId, Timestamp};

use crate::commands::{Kind, Node, parse_u32, print_help, with_tenant};
use crate::error::{Error, Usage, msg};

const DOCS: &str = "https://mattrax.app/docs/management/audit-log";

pub const COMMAND: Node = Node {
    name: "audit",
    about: "List and read the tenant's audit log",
    usage: "mttx audit <action>",
    kind: Kind::Group {
        children: &[LIST, GET, TAIL],
        default: None,
    },
};

const LIST: Node = Node {
    name: "list",
    about: "List audit events, newest first",
    usage: "mttx audit list [-q <query>] [--limit <n>] [--all] [--json]",
    kind: Kind::Leaf(list),
};

const GET: Node = Node {
    name: "get",
    about: "Show one audit event",
    usage: "mttx audit get <id> [--json]",
    kind: Kind::Leaf(get),
};

const TAIL: Node = Node {
    name: "tail",
    about: "Follow audit events as they are committed",
    usage: "mttx audit tail [-q <query>] [--json]",
    kind: Kind::Leaf(tail),
};

/// The examples are parsed by the query syntax's own parser in the tests, so they stay valid.
const TAIL_EXAMPLES: [&str; 3] = [
    "kind:device.* outcome:failure",
    "actor.email:*@acme.com",
    "device:dev_01K00000000000000000000000 -kind:device.sync",
];

const LIST_EXAMPLES: [&str; 3] = [
    "kind:deployment.* after:-24h",
    "outcome:failure actor.email:*@acme.com",
    "device:dev_01K00000000000000000000000 -kind:device.sync",
];

fn print_list_help(action: &Node) {
    print_help(action);
    println!();
    println!("Options:");
    println!("  -q, --query <query>  Only events matching this filter");
    println!("      --limit <n>      Events per page, 1 to 500 (default 100)");
    println!("      --all            Read every page, not just the first");
    println!("      --json           Print one JSON event per line");
    println!("  -h, --help           Print help");
    println!();
    println!("Query examples:");
    for example in LIST_EXAMPLES {
        println!("  mttx audit list -q '{example}'");
    }
    println!();
    println!("Docs: {DOCS}");
}

fn print_tail_help(action: &Node) {
    print_help(action);
    println!();
    println!("Options:");
    println!("  -q, --query <query>  Only events matching this filter");
    println!("      --json           Print one JSON event per line");
    println!("  -h, --help           Print help");
    println!();
    println!("Query examples:");
    for example in TAIL_EXAMPLES {
        println!("  mttx audit tail -q '{example}'");
    }
    println!();
    println!("Exit status: 0 when stopped with Ctrl-C, 1 when the server ends the stream,");
    println!("such as when the session is revoked.");
    println!();
    println!("Docs: {DOCS}");
}

fn tail(parser: &mut lexopt::Parser, action: &'static Node) -> Result<(), Error> {
    let mut query = None;
    let mut json = false;
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => {
                print_tail_help(action);
                return Ok(());
            }
            Short('q') | Long("query") => query = Some(parser.value()?.string()?),
            Long("json") => json = true,
            arg => return Err(Usage::unexpected(arg).into()),
        }
    }
    with_tenant(async |client, tenant| {
        let stream = client.audit_stream(tenant, query.clone(), None);
        if !json {
            println!("{}", header());
        }
        follow(stream, json, query.as_deref()).await
    })
}

/// Prints the events of `stream` until Ctrl-C, which ends the stream cleanly. Ctrl-C is
/// polled first, so it is never starved by a busy stream.
async fn follow(mut stream: AuditStream<'_>, json: bool, query: Option<&str>) -> Result<(), Error> {
    let mut interrupt = std::pin::pin!(tokio::signal::ctrl_c());
    loop {
        let next = std::pin::pin!(stream.next());
        match select(interrupt.as_mut(), next).await {
            Either::Left(_) => return Ok(()),
            Either::Right((event, _)) => {
                let event = event.map_err(|error| stream_error(query, error))?;
                if json {
                    println!("{}", serde_json::to_string(&event)?);
                } else {
                    println!("{}", row(&event));
                }
            }
        }
    }
}

fn stream_error(query: Option<&str>, error: CallError<StreamAuditEventsError>) -> Error {
    if let CallError::Api(failure) = &error
        && let StreamAuditEventsError::InvalidAuditQuery { query: issue, .. } = &failure.error
    {
        return msg(render_query_issue(query.unwrap_or_default(), issue));
    }
    crate::error::client(mttx_client::Error::from(error))
}

fn list(parser: &mut lexopt::Parser, action: &'static Node) -> Result<(), Error> {
    let mut query = None;
    let mut limit = None;
    let mut all = false;
    let mut json = false;
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => {
                print_list_help(action);
                return Ok(());
            }
            Short('q') | Long("query") => query = Some(parser.value()?.string()?),
            Long("limit") => limit = Some(parse_u32(parser, "--limit")?),
            Long("all") => all = true,
            Long("json") => json = true,
            arg => return Err(Usage::unexpected(arg).into()),
        }
    }
    with_tenant(async |client, tenant| {
        let mut cursor = None;
        let mut shown = 0_usize;
        loop {
            let page = client
                .audit_list(tenant, query.clone(), cursor.take(), limit)
                .await
                .map_err(|error| list_failure(query.as_deref(), error))?;
            if json {
                for event in &page.items {
                    println!("{}", serde_json::to_string(event)?);
                }
            } else {
                if shown == 0 && !page.items.is_empty() {
                    println!("{}", header());
                }
                for event in &page.items {
                    println!("{}", row(event));
                }
            }
            shown += page.items.len();
            match page.next_cursor {
                Some(next) if all => cursor = Some(next),
                Some(_) => {
                    eprintln!("More events. Pass --all to read every page.");
                    break;
                }
                None => break,
            }
        }
        if shown == 0 && !json {
            println!("No audit events.");
        }
        Ok::<(), Error>(())
    })
}

fn list_failure(query: Option<&str>, error: CallError<ListAuditEventsError>) -> Error {
    if let CallError::Api(failure) = &error
        && let ListAuditEventsError::InvalidAuditQuery { query: issue, .. } = &failure.error
    {
        return msg(render_query_issue(query.unwrap_or_default(), issue));
    }
    crate::error::client(mttx_client::Error::from(error))
}

fn print_get_help(action: &Node) {
    print_help(action);
    println!();
    println!("Options:");
    println!("      --json   Print the event as JSON");
    println!("  -h, --help   Print help");
    println!();
    println!("Docs: {DOCS}");
}

fn get(parser: &mut lexopt::Parser, action: &'static Node) -> Result<(), Error> {
    let mut id = None;
    let mut json = false;
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => {
                print_get_help(action);
                return Ok(());
            }
            Long("json") => json = true,
            Value(value) if id.is_none() => id = Some(value.string()?),
            Value(_) => return Err(Usage::new("unexpected extra argument").into()),
            arg => return Err(Usage::unexpected(arg).into()),
        }
    }
    let id = id.ok_or_else(|| Usage::new("an audit event id is required"))?;
    let id: AuditEventId = id
        .parse()
        .map_err(|error| Usage::new(format!("invalid audit event id '{id}': {error}")))?;
    with_tenant(async |client, tenant| {
        let event = client
            .audit_get(tenant, &id)
            .await
            .map_err(|error| crate::error::client(mttx_client::Error::from(error)))?;
        if json {
            println!("{}", serde_json::to_string_pretty(&event)?);
        } else {
            print!("{}", detail(&event));
        }
        Ok::<(), Error>(())
    })
}

const TIME_WIDTH: usize = 20;
const KIND_WIDTH: usize = 28;
const OUTCOME_WIDTH: usize = 7;
const ACTOR_WIDTH: usize = 24;

/// The column titles for `row`.
pub fn header() -> String {
    format!(
        "{:<TIME_WIDTH$}  {:<KIND_WIDTH$}  {:<OUTCOME_WIDTH$}  {:<ACTOR_WIDTH$}  SUMMARY",
        "TIME", "KIND", "OUTCOME", "ACTOR"
    )
}

/// One event as a table row: when, what, how it ended, who, and its summary.
pub fn row(event: &AuditEvent) -> String {
    format!(
        "{:<TIME_WIDTH$}  {:<KIND_WIDTH$}  {:<OUTCOME_WIDTH$}  {:<ACTOR_WIDTH$}  {}",
        when(&event.at),
        clip(event.data.kind().as_str(), KIND_WIDTH),
        event.outcome.as_str(),
        clip(&actor_label(&event.actor), ACTOR_WIDTH),
        event.summary,
    )
}

/// The event's fields, one per line, with its data pretty-printed after them.
pub fn detail(event: &AuditEvent) -> String {
    let mut out = String::new();
    let mut field = |name: &str, value: String| out.push_str(&format!("{name:<10}{value}\n"));
    field("id", event.id.to_string());
    field("time", when(&event.at));
    field("kind", event.data.kind().as_str().to_owned());
    field("outcome", outcome_label(&event.outcome));
    field("actor", actor_detail(&event.actor));
    field("origin", origin_label(event.origin.as_ref()));
    field("tenant", event.tenant.to_string());
    field("summary", event.summary.clone());
    out.push('\n');
    out.push_str(&serde_json::to_string_pretty(&event.data).unwrap_or_default());
    out.push('\n');
    out
}

/// A timestamp as RFC 3339 in UTC, without fractional seconds.
fn when(at: &Timestamp) -> String {
    trim_fraction(&at.to_string())
}

/// Drops the fractional seconds from an RFC 3339 timestamp, keeping the offset.
fn trim_fraction(text: &str) -> String {
    let Some(dot) = text.find('.') else {
        return text.to_owned();
    };
    let end = text[dot + 1..]
        .find(|c: char| !c.is_ascii_digit())
        .map_or(text.len(), |digits| dot + 1 + digits);
    format!("{}{}", &text[..dot], &text[end..])
}

/// The short name of who acted: an email or subject, a device, or a background task.
fn actor_label(actor: &AuditActor) -> String {
    match actor {
        AuditActor::Identity { email, subject, .. } => email
            .as_ref()
            .map_or_else(|| subject.clone(), ToString::to_string),
        AuditActor::Device { device, .. } => format!("device {device}"),
        AuditActor::System { task } => format!("system {}", task.as_str()),
    }
}

fn actor_detail(actor: &AuditActor) -> String {
    match actor {
        AuditActor::Identity {
            provider,
            credential,
            session,
            ..
        } => {
            let session = session
                .as_ref()
                .map_or_else(String::new, |hint| format!(", session {}", hint.as_str()));
            format!(
                "{} via {provider} ({}{session})",
                actor_label(actor),
                credential.as_str()
            )
        }
        AuditActor::Device { device, platform } => {
            format!("device {device} ({})", platform.as_str())
        }
        AuditActor::System { task } => format!("system task {}", task.as_str()),
    }
}

fn origin_label(origin: Option<&RequestOrigin>) -> String {
    let Some(origin) = origin else {
        return "none".to_owned();
    };
    let mut parts = vec![origin.ip.to_string()];
    if let Some(agent) = &origin.user_agent {
        parts.push(agent.clone());
    }
    if let Some(location) = &origin.location {
        let place = [&location.city, &location.region, &location.country]
            .into_iter()
            .flatten()
            .cloned()
            .collect::<Vec<_>>()
            .join(", ");
        if !place.is_empty() {
            parts.push(place);
        }
    }
    parts.join(" · ")
}

fn outcome_label(outcome: &mttx_domain::audit::Outcome) -> String {
    use mttx_domain::audit::Outcome;
    match outcome {
        Outcome::Success => "success".to_owned(),
        Outcome::Failure { code, message } => format!("failure {code}: {message}"),
        Outcome::Denied { reason } => format!("denied: {reason}"),
    }
}

/// Shortens `text` to `width` characters, ending with `…` when it is cut.
fn clip(text: &str, width: usize) -> String {
    if text.chars().count() <= width {
        return text.to_owned();
    }
    let mut clipped: String = text.chars().take(width.saturating_sub(1)).collect();
    clipped.push('…');
    clipped
}

/// The server's answer to a query it can't parse: where it stopped, the query with a caret under that
/// point, and the closest valid spelling when there is one.
pub fn render_query_issue(query: &str, issue: &AuditQueryIssue) -> String {
    let at = usize::try_from(issue.position)
        .unwrap_or(usize::MAX)
        .min(query.len());
    let column = query.get(..at).map_or(at, |before| before.chars().count());
    let mut out = format!("invalid audit query: {}\n", issue.message);
    out.push_str(&format!("  {query}\n"));
    out.push_str(&format!("  {}^\n", " ".repeat(column)));
    if let Some(suggestion) = &issue.suggestion {
        out.push_str(&format!("did you mean '{suggestion}'?\n"));
    }
    out.trim_end().to_owned()
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    reason = "tests fail loudly when their setup is wrong"
)]
mod tests {
    use mttx_domain::Timestamp;
    use mttx_domain::audit::query;

    use super::*;

    #[tear_pbt::test]
    fn a_clipped_cell_fits_its_width(text: String, width: u8) {
        let width = usize::from(width);
        let clipped = clip(&text, width);
        assert!(clipped.chars().count() <= width.max(1));
        if text.chars().count() <= width {
            assert_eq!(clipped, text);
        }
    }

    #[tear_pbt::test]
    fn dropping_the_fraction_keeps_the_rest_of_the_timestamp(second: u8, fraction: u32) {
        let with_fraction = format!("2026-12-29T10:00:{second:02}.{fraction:09}Z");
        assert_eq!(
            trim_fraction(&with_fraction),
            format!("2026-12-29T10:00:{second:02}Z")
        );
    }

    #[tear_pbt::test]
    fn an_event_time_is_whole_seconds_in_utc(seconds: u32) {
        let at = Timestamp::from_unix_timestamp(i64::from(seconds)).unwrap();
        let text = when(&at);
        assert!(!text.contains('.'), "{text}");
        assert!(text.ends_with('Z'), "{text}");
    }

    #[tear_pbt::test]
    fn the_caret_sits_under_the_position_it_names(query: String, position: u8) {
        let query: String = query
            .chars()
            .filter(|c| c.is_ascii_graphic() || *c == ' ')
            .collect();
        let issue = AuditQueryIssue {
            position: u32::from(position),
            message: "unknown key".to_owned(),
            suggestion: None,
        };
        let rendered = render_query_issue(&query, &issue);
        let lines: Vec<&str> = rendered.lines().collect();
        let column = usize::from(position).min(query.len());

        assert_eq!(lines[1], format!("  {query}"));
        assert_eq!(lines[2], format!("  {}^", " ".repeat(column)));
    }

    #[test]
    fn the_help_examples_are_valid_queries() {
        let now = Timestamp::from_unix_timestamp(1_800_000_000).unwrap();
        for example in LIST_EXAMPLES.into_iter().chain(TAIL_EXAMPLES) {
            let parsed = query::parse(example, now);
            assert!(parsed.is_ok(), "{example}: {parsed:?}");
        }
    }
}
