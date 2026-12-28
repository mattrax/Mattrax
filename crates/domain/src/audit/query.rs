//! The audit log's filter language.
//!
//! A query such as `kind:device.* outcome:failure -kind:device.sync after:-24h "lock"`
//! parses to an [`AuditFilter`]. Whitespace joins terms with AND, the uppercase `OR`
//! joins alternatives, a leading `-` negates a term or group, and parentheses group.
//! `key:value` terms match typed fields; any other word or quoted phrase matches the
//! event's summary. [`AuditFilter`] prints back to canonical text that parses to the
//! same filter.

use std::fmt;

use serde::de::Error as DeError;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use specta::Type;

use super::{
    ActorKind, AuditActor, AuditEvent, AuditKind, Credential, IpNet, OutcomeKind, platform_name,
};
use crate::{CommandId, DeploymentId, DeviceId, DevicePlatform, ParseError, SecretName, Timestamp};

/// The longest query the parser accepts, in bytes.
pub const MAX_QUERY_BYTES: usize = 2048;
/// The most terms a query may contain.
pub const MAX_TERMS: usize = 64;

const KEYS: &[&str] = &[
    "kind",
    "outcome",
    "actor",
    "actor.provider",
    "actor.subject",
    "actor.email",
    "actor.kind",
    "credential",
    "device",
    "platform",
    "deployment",
    "command",
    "secret",
    "ip",
    "country",
    "after",
    "before",
];

/// A filter over audit events.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "op", content = "value", rename_all = "snake_case")]
pub enum AuditFilter {
    /// Matches every event. The empty query.
    All,
    /// Every filter must match.
    And(Vec<AuditFilter>),
    /// At least one filter must match.
    Or(Vec<AuditFilter>),
    /// The filter must not match.
    Not(Box<AuditFilter>),
    /// One condition on an event.
    Term(Term),
}

/// One condition on an audit event.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "field", content = "value", rename_all = "snake_case")]
pub enum Term {
    /// The event's kind: an exact name, or a prefix ending in `*`.
    Kind(KindPattern),
    /// The event's outcome.
    Outcome(OutcomeKind),
    /// The identity's email or subject, exactly.
    Actor(String),
    /// The identity's provider, exactly.
    ActorProvider(String),
    /// The identity's subject, exactly.
    ActorSubject(String),
    /// The identity's email, where `*` matches any text.
    ActorEmail(Pattern),
    /// The kind of actor.
    ActorKind(ActorKind),
    /// How the identity presented its credential.
    Credential(Credential),
    /// The device the event is about, or the device that acted.
    Device(DeviceId),
    /// The platform of the device the event is about, or of the device that acted.
    Platform(DevicePlatform),
    /// The deployment the event is about.
    Deployment(DeploymentId),
    /// The device command or action the event is about.
    Command(CommandId),
    /// The secret the event is about.
    Secret(SecretName),
    /// The request's client address is in this address or range.
    Ip(IpNet),
    /// The client's country code, ignoring ASCII case.
    Country(String),
    /// The event happened at or after this time.
    After(Timestamp),
    /// The event happened at or before this time.
    Before(Timestamp),
    /// The event's summary contains this text, ignoring ASCII case.
    Text(String),
}

/// The kind of event a term matches: one kind, or every kind whose name starts with a prefix.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KindPattern {
    /// Exactly this kind.
    Exact(AuditKind),
    /// Every kind whose dotted name starts with this text, such as `device.` for every device kind.
    Prefix(String),
}

impl KindPattern {
    /// Parses a kind name, or a prefix of one followed by `*`. A prefix must start at least one kind.
    pub fn parse(value: &str) -> Option<Self> {
        match value.strip_suffix('*') {
            Some(prefix) => (!prefix.is_empty()
                && AuditKind::ALL
                    .iter()
                    .any(|kind| kind.as_str().starts_with(prefix)))
            .then(|| Self::Prefix(prefix.to_owned())),
            None => AuditKind::parse(value).map(Self::Exact),
        }
    }

    fn matches(&self, kind: AuditKind) -> bool {
        match self {
            Self::Exact(exact) => *exact == kind,
            Self::Prefix(prefix) => kind.as_str().starts_with(prefix.as_str()),
        }
    }
}

impl fmt::Display for KindPattern {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Exact(kind) => f.write_str(kind.as_str()),
            Self::Prefix(prefix) => write!(f, "{prefix}*"),
        }
    }
}

impl Serialize for KindPattern {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_string())
    }
}

impl<'de> Deserialize<'de> for KindPattern {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = String::deserialize(deserializer)?;
        Self::parse(&value).ok_or_else(|| DeError::custom(format!("unknown kind '{value}'")))
    }
}

impl Type for KindPattern {
    fn definition(_types: &mut specta::Types) -> specta::datatype::DataType {
        specta::datatype::DataType::Primitive(specta::datatype::Primitive::str)
    }
}

/// Text that matches an email address, where `*` matches any run of characters. Matching ignores ASCII case.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(transparent)]
pub struct Pattern(String);

impl Pattern {
    /// A pattern, or `None` when it is empty.
    pub fn parse(value: &str) -> Option<Self> {
        (!value.is_empty()).then(|| Self(value.to_owned()))
    }

    /// The pattern's text.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Whether `text` matches the pattern.
    pub fn matches(&self, text: &str) -> bool {
        glob(&self.0.to_ascii_lowercase(), &text.to_ascii_lowercase())
    }
}

fn glob(pattern: &str, text: &str) -> bool {
    let parts: Vec<&str> = pattern.split('*').collect();
    let (Some(first), Some(last)) = (parts.first(), parts.last()) else {
        return false;
    };
    if parts.len() == 1 {
        return text == pattern;
    }
    let Some(mut rest) = text.strip_prefix(first) else {
        return false;
    };
    for middle in &parts[1..parts.len() - 1] {
        match rest.find(middle) {
            Some(index) => rest = &rest[index + middle.len()..],
            None => return false,
        }
    }
    rest.ends_with(last)
}

/// Why a query did not parse: where, what, and the closest valid spelling when there is one.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct QueryError {
    /// The byte offset in the query where the problem starts.
    pub position: usize,
    /// What is wrong.
    pub message: String,
    /// The closest valid spelling, such as `kind` for `knd`.
    pub suggestion: Option<String>,
}

impl fmt::Display for QueryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} at {}", self.message, self.position)?;
        match &self.suggestion {
            Some(suggestion) => write!(f, " (did you mean `{suggestion}`?)"),
            None => Ok(()),
        }
    }
}

impl std::error::Error for QueryError {}

impl AuditFilter {
    /// Whether an event matches the filter. The reference evaluator: a query's SQL must return the events this accepts.
    pub fn matches(&self, event: &AuditEvent) -> bool {
        match self {
            Self::All => true,
            Self::And(filters) => filters.iter().all(|filter| filter.matches(event)),
            Self::Or(filters) => filters.iter().any(|filter| filter.matches(event)),
            Self::Not(filter) => !filter.matches(event),
            Self::Term(term) => term.matches(event),
        }
    }
}

impl Term {
    fn matches(&self, event: &AuditEvent) -> bool {
        let subjects = event.data.subjects();
        match self {
            Self::Kind(pattern) => pattern.matches(event.data.kind()),
            Self::Outcome(kind) => event.outcome.kind() == *kind,
            Self::Actor(value) => match &event.actor {
                AuditActor::Identity { subject, email, .. } => {
                    eq_ignore_case(subject, value)
                        || email
                            .as_ref()
                            .is_some_and(|email| eq_ignore_case(email.as_str(), value))
                }
                _ => false,
            },
            Self::ActorProvider(value) => {
                matches!(&event.actor, AuditActor::Identity { provider, .. } if provider == value)
            }
            Self::ActorSubject(value) => {
                matches!(&event.actor, AuditActor::Identity { subject, .. } if subject == value)
            }
            Self::ActorEmail(pattern) => matches!(
                &event.actor,
                AuditActor::Identity { email: Some(email), .. } if pattern.matches(email.as_str())
            ),
            Self::ActorKind(kind) => event.actor.actor_kind() == *kind,
            Self::Credential(credential) => matches!(
                &event.actor,
                AuditActor::Identity { credential: actual, .. } if actual == credential
            ),
            Self::Device(id) => {
                subjects.device.as_ref() == Some(id)
                    || matches!(&event.actor, AuditActor::Device { device, .. } if device == id)
            }
            Self::Platform(platform) => {
                event.data.platform() == Some(*platform)
                    || matches!(
                        &event.actor,
                        AuditActor::Device { platform: actual, .. } if actual == platform
                    )
            }
            Self::Deployment(id) => subjects.deployment.as_ref() == Some(id),
            Self::Command(id) => subjects.command.as_ref() == Some(id),
            Self::Secret(name) => subjects.secret.as_ref() == Some(name),
            Self::Ip(net) => event
                .origin
                .as_ref()
                .is_some_and(|origin| net.contains(origin.ip)),
            Self::Country(country) => event
                .origin
                .as_ref()
                .and_then(|origin| origin.location.as_ref())
                .and_then(|location| location.country.as_deref())
                .is_some_and(|actual| eq_ignore_case(actual, country)),
            Self::After(at) => event.at >= *at,
            Self::Before(at) => event.at <= *at,
            Self::Text(text) => event
                .summary
                .to_ascii_lowercase()
                .contains(&text.to_ascii_lowercase()),
        }
    }
}

fn eq_ignore_case(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
}

impl fmt::Display for AuditFilter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::All => Ok(()),
            Self::Term(term) => write!(f, "{term}"),
            Self::And(filters) => {
                write_joined(f, filters, " ", |filter| matches!(filter, Self::Or(_)))
            }
            Self::Or(filters) => write_joined(f, filters, " OR ", |_| false),
            Self::Not(filter) => {
                f.write_str("-")?;
                if matches!(filter.as_ref(), Self::And(_) | Self::Or(_)) {
                    write!(f, "({filter})")
                } else {
                    write!(f, "{filter}")
                }
            }
        }
    }
}

fn write_joined(
    f: &mut fmt::Formatter<'_>,
    filters: &[AuditFilter],
    separator: &str,
    parenthesise: impl Fn(&AuditFilter) -> bool,
) -> fmt::Result {
    for (index, filter) in filters.iter().enumerate() {
        if index > 0 {
            f.write_str(separator)?;
        }
        if parenthesise(filter) {
            write!(f, "({filter})")?;
        } else {
            write!(f, "{filter}")?;
        }
    }
    Ok(())
}

impl fmt::Display for Term {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Kind(pattern) => write_field(f, "kind", &pattern.to_string()),
            Self::Outcome(kind) => write!(f, "outcome:{}", kind.as_str()),
            Self::Actor(value) => write_field(f, "actor", value),
            Self::ActorProvider(value) => write_field(f, "actor.provider", value),
            Self::ActorSubject(value) => write_field(f, "actor.subject", value),
            Self::ActorEmail(pattern) => write_field(f, "actor.email", pattern.as_str()),
            Self::ActorKind(kind) => write!(f, "actor.kind:{}", kind.as_str()),
            Self::Credential(credential) => write!(f, "credential:{}", credential.as_str()),
            Self::Device(id) => write!(f, "device:{id}"),
            Self::Platform(platform) => write!(f, "platform:{}", platform_name(*platform)),
            Self::Deployment(id) => write!(f, "deployment:{id}"),
            Self::Command(id) => write!(f, "command:{id}"),
            Self::Secret(name) => write!(f, "secret:{name}"),
            Self::Ip(net) => write!(f, "ip:{net}"),
            Self::Country(country) => write_field(f, "country", country),
            Self::After(at) => write!(f, "after:{at}"),
            Self::Before(at) => write!(f, "before:{at}"),
            Self::Text(text) => write_text(f, text),
        }
    }
}

fn write_field(f: &mut fmt::Formatter<'_>, key: &str, value: &str) -> fmt::Result {
    write!(f, "{key}:")?;
    write_value(f, value)
}

fn write_value(f: &mut fmt::Formatter<'_>, value: &str) -> fmt::Result {
    if is_bare(value) {
        f.write_str(value)
    } else {
        write_quoted(f, value)
    }
}

fn write_text(f: &mut fmt::Formatter<'_>, text: &str) -> fmt::Result {
    if is_bare(text) && !text.contains(':') && !text.starts_with('-') && text != "OR" {
        f.write_str(text)
    } else {
        write_quoted(f, text)
    }
}

fn write_quoted(f: &mut fmt::Formatter<'_>, value: &str) -> fmt::Result {
    f.write_str("\"")?;
    for c in value.chars() {
        if matches!(c, '"' | '\\') {
            f.write_str("\\")?;
        }
        write!(f, "{c}")?;
    }
    f.write_str("\"")
}

fn is_bare(value: &str) -> bool {
    !value.is_empty()
        && value
            .chars()
            .all(|c| !c.is_whitespace() && !matches!(c, '(' | ')' | '"' | '\\'))
}

/// Parses a query. `now` anchors relative times such as `-24h`. The empty query, or one with only whitespace, is [`AuditFilter::All`].
pub fn parse(input: &str, now: Timestamp) -> Result<AuditFilter, QueryError> {
    if input.len() > MAX_QUERY_BYTES {
        return Err(error(
            MAX_QUERY_BYTES,
            format!("a query is at most {MAX_QUERY_BYTES} bytes"),
            None,
        ));
    }
    let tokens = lex(input)?;
    if tokens.is_empty() {
        return Ok(AuditFilter::All);
    }
    let mut parser = Parser {
        tokens,
        next: 0,
        now,
        terms: 0,
        end: input.len(),
    };
    let filter = parser.expr()?;
    match parser.peek().cloned() {
        None => Ok(filter),
        Some(token) => Err(error(token.position(), "unexpected `)`", None)),
    }
}

fn error(position: usize, message: impl Into<String>, suggestion: Option<String>) -> QueryError {
    QueryError {
        position,
        message: message.into(),
        suggestion,
    }
}

#[derive(Clone, Debug)]
enum Token {
    LParen(usize),
    RParen(usize),
    Minus(usize),
    Or(usize),
    Word(Word),
}

impl Token {
    fn position(&self) -> usize {
        match self {
            Self::LParen(position)
            | Self::RParen(position)
            | Self::Minus(position)
            | Self::Or(position) => *position,
            Self::Word(word) => word.start,
        }
    }
}

#[derive(Clone, Debug)]
struct Word {
    start: usize,
    chars: Vec<(char, bool)>,
}

impl Word {
    fn split(&self) -> (Option<String>, String) {
        let text = |chars: &[(char, bool)]| chars.iter().map(|(c, _)| *c).collect::<String>();
        match self
            .chars
            .iter()
            .position(|(c, quoted)| *c == ':' && !quoted)
        {
            Some(index) => (
                Some(text(&self.chars[..index])),
                text(&self.chars[index + 1..]),
            ),
            None => (None, text(&self.chars)),
        }
    }
}

fn is_break(c: char) -> bool {
    c.is_whitespace() || c == '(' || c == ')'
}

fn lex(input: &str) -> Result<Vec<Token>, QueryError> {
    let mut tokens = Vec::new();
    let mut chars = input.char_indices().peekable();
    while let Some((position, c)) = chars.next() {
        match c {
            _ if c.is_whitespace() => {}
            '(' => tokens.push(Token::LParen(position)),
            ')' => tokens.push(Token::RParen(position)),
            '-' => tokens.push(Token::Minus(position)),
            _ => {
                let mut parts = Vec::new();
                let mut current = Some((position, c));
                while let Some((at, c)) = current {
                    if c == '"' {
                        read_quoted(&mut chars, at, &mut parts)?;
                    } else {
                        parts.push((c, false));
                    }
                    current = match chars.peek().copied() {
                        Some((_, next)) if !is_break(next) => chars.next(),
                        _ => None,
                    };
                }
                if matches!(parts.as_slice(), [('O', false), ('R', false)]) {
                    tokens.push(Token::Or(position));
                } else {
                    tokens.push(Token::Word(Word {
                        start: position,
                        chars: parts,
                    }));
                }
            }
        }
    }
    Ok(tokens)
}

fn read_quoted(
    chars: &mut std::iter::Peekable<std::str::CharIndices<'_>>,
    start: usize,
    parts: &mut Vec<(char, bool)>,
) -> Result<(), QueryError> {
    loop {
        match chars.next() {
            None => return Err(error(start, "unterminated quote", None)),
            Some((_, '"')) => return Ok(()),
            Some((_, '\\')) => match chars.peek().copied() {
                Some((_, escaped @ ('\\' | '"'))) => {
                    chars.next();
                    parts.push((escaped, true));
                }
                _ => parts.push(('\\', true)),
            },
            Some((_, c)) => parts.push((c, true)),
        }
    }
}

struct Parser {
    tokens: Vec<Token>,
    next: usize,
    now: Timestamp,
    terms: usize,
    end: usize,
}

impl Parser {
    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.next)
    }

    fn starts_unary(&self) -> bool {
        matches!(
            self.peek(),
            Some(Token::Minus(_) | Token::LParen(_) | Token::Word(_))
        )
    }

    fn expr(&mut self) -> Result<AuditFilter, QueryError> {
        let mut alternatives = vec![self.and_expr()?];
        while let Some(Token::Or(position)) = self.peek().cloned() {
            self.next += 1;
            if !self.starts_unary() {
                return Err(error(position, "`OR` needs a term after it", None));
            }
            alternatives.push(self.and_expr()?);
        }
        Ok(or_of(alternatives))
    }

    fn and_expr(&mut self) -> Result<AuditFilter, QueryError> {
        let mut items = vec![self.unary()?];
        while self.starts_unary() {
            items.push(self.unary()?);
        }
        Ok(and_of(items))
    }

    fn unary(&mut self) -> Result<AuditFilter, QueryError> {
        let Some(token) = self.peek().cloned() else {
            return Err(error(self.end, "expected a term", None));
        };
        self.next += 1;
        match token {
            Token::Minus(position) => match self.peek() {
                None | Some(Token::RParen(_) | Token::Or(_)) => Err(error(
                    position,
                    "`-` needs a term or a group after it",
                    None,
                )),
                Some(_) => Ok(AuditFilter::Not(Box::new(self.unary()?))),
            },
            Token::LParen(position) => {
                if matches!(self.peek(), Some(Token::RParen(_))) {
                    return Err(error(position, "empty group", None));
                }
                let inner = self.expr()?;
                match self.peek() {
                    Some(Token::RParen(_)) => {
                        self.next += 1;
                        Ok(inner)
                    }
                    _ => Err(error(position, "missing `)` for this `(`", None)),
                }
            }
            Token::Word(word) => self.term(word),
            Token::RParen(position) => Err(error(position, "unexpected `)`", None)),
            Token::Or(position) => Err(error(position, "`OR` needs a term before it", None)),
        }
    }

    fn term(&mut self, word: Word) -> Result<AuditFilter, QueryError> {
        self.terms += 1;
        if self.terms > MAX_TERMS {
            return Err(error(
                word.start,
                format!("a query has at most {MAX_TERMS} terms"),
                None,
            ));
        }
        let term = match word.split() {
            (None, text) => Term::Text(text),
            (Some(key), value) => keyed(&key, &value, self.now, word.start)?,
        };
        Ok(AuditFilter::Term(term))
    }
}

fn keyed(key: &str, value: &str, now: Timestamp, position: usize) -> Result<Term, QueryError> {
    let key = key.to_ascii_lowercase();
    if !KEYS.contains(&key.as_str()) {
        return Err(unknown(
            "key",
            &key,
            position,
            KEYS.iter().map(|key| (*key).to_owned()),
        ));
    }
    if value.is_empty() {
        return Err(error(position, format!("`{key}:` needs a value"), None));
    }
    let lower = value.to_ascii_lowercase();
    let term = match key.as_str() {
        "kind" => KindPattern::parse(&lower)
            .map(Term::Kind)
            .ok_or_else(|| unknown("kind", value, position, kind_candidates()))?,
        "outcome" => OutcomeKind::parse(&lower)
            .map(Term::Outcome)
            .ok_or_else(|| {
                unknown(
                    "outcome",
                    value,
                    position,
                    names(OutcomeKind::ALL.map(OutcomeKind::as_str)),
                )
            })?,
        "actor" => Term::Actor(value.to_owned()),
        "actor.provider" => Term::ActorProvider(value.to_owned()),
        "actor.subject" => Term::ActorSubject(value.to_owned()),
        "actor.email" => Pattern::parse(value)
            .map(Term::ActorEmail)
            .ok_or_else(|| error(position, "`actor.email:` needs a value", None))?,
        "actor.kind" => ActorKind::parse(&lower)
            .map(Term::ActorKind)
            .ok_or_else(|| {
                unknown(
                    "actor kind",
                    value,
                    position,
                    names(ActorKind::ALL.map(ActorKind::as_str)),
                )
            })?,
        "credential" => Credential::parse(&lower)
            .map(Term::Credential)
            .ok_or_else(|| {
                unknown(
                    "credential",
                    value,
                    position,
                    names(Credential::ALL.map(Credential::as_str)),
                )
            })?,
        "device" => DeviceId::parse(value)
            .map(Term::Device)
            .map_err(|problem| parse_error(position, &problem))?,
        "platform" => match lower.as_str() {
            "android" => Term::Platform(DevicePlatform::Android),
            "apple" => Term::Platform(DevicePlatform::Apple),
            _ => {
                return Err(unknown(
                    "platform",
                    value,
                    position,
                    names(["android", "apple"]),
                ));
            }
        },
        "deployment" => DeploymentId::parse(value)
            .map(Term::Deployment)
            .map_err(|problem| parse_error(position, &problem))?,
        "command" => CommandId::parse(value)
            .map(Term::Command)
            .map_err(|problem| parse_error(position, &problem))?,
        "secret" => SecretName::parse(value)
            .map(Term::Secret)
            .map_err(|problem| parse_error(position, &problem))?,
        "ip" => IpNet::parse(value)
            .map(Term::Ip)
            .map_err(|problem| parse_error(position, &problem))?,
        "country" => Term::Country(value.to_ascii_uppercase()),
        "after" => parse_time(value, now)
            .map(Term::After)
            .map_err(|message| time_error(position, message))?,
        "before" => parse_time(value, now)
            .map(Term::Before)
            .map_err(|message| time_error(position, message))?,
        _ => {
            return Err(unknown(
                "key",
                &key,
                position,
                KEYS.iter().map(|key| (*key).to_owned()),
            ));
        }
    };
    Ok(term)
}

fn parse_error(position: usize, problem: &ParseError) -> QueryError {
    error(position, problem.to_string(), None)
}

fn time_error(position: usize, message: String) -> QueryError {
    error(
        position,
        message,
        Some("-24h, or a time such as 2026-12-28T10:00:00Z".to_owned()),
    )
}

fn unknown(
    what: &str,
    value: &str,
    position: usize,
    candidates: impl IntoIterator<Item = String>,
) -> QueryError {
    error(
        position,
        format!("unknown {what} `{value}`"),
        closest(value, candidates),
    )
}

fn names<'a>(values: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    values.into_iter().map(str::to_owned).collect()
}

fn kind_candidates() -> Vec<String> {
    let mut candidates = names(AuditKind::ALL.iter().map(|kind| kind.as_str()));
    candidates.extend(
        AuditKind::ALL
            .iter()
            .map(|kind| format!("{}.*", kind.family())),
    );
    candidates
}

fn closest(value: &str, candidates: impl IntoIterator<Item = String>) -> Option<String> {
    candidates
        .into_iter()
        .min_by_key(|candidate| edit_distance(value, candidate))
}

fn edit_distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, a_char) in a.chars().enumerate() {
        let mut diagonal = row[0];
        row[0] = i + 1;
        for (j, b_char) in b.iter().enumerate() {
            let above = row[j + 1];
            row[j + 1] = (row[j] + 1)
                .min(above + 1)
                .min(diagonal + usize::from(a_char != *b_char));
            diagonal = above;
        }
    }
    row[b.len()]
}

fn parse_time(value: &str, now: Timestamp) -> Result<Timestamp, String> {
    let Some(relative) = value.strip_prefix('-') else {
        return Timestamp::parse(value).map_err(|_| format!("`{value}` is not a time"));
    };
    let unit_length = relative.chars().last().map_or(0, char::len_utf8);
    let (digits, unit) = relative.split_at(relative.len() - unit_length);
    let multiplier: i64 = match unit {
        "s" => 1,
        "m" => 60,
        "h" => 3_600,
        "d" => 86_400,
        _ => return Err(format!("`{value}` needs a unit: s, m, h or d")),
    };
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(format!("`{value}` is not a time"));
    }
    let too_large = || format!("`{value}` is too large");
    let amount: i64 = digits.parse().map_err(|_| too_large())?;
    let seconds = amount.checked_mul(multiplier).ok_or_else(too_large)?;
    Ok(now.add_seconds(-seconds))
}

fn and_of(items: Vec<AuditFilter>) -> AuditFilter {
    let mut flat = Vec::new();
    for item in items {
        match item {
            AuditFilter::And(inner) => flat.extend(inner),
            other => flat.push(other),
        }
    }
    if flat.len() <= 1 {
        return flat.pop().unwrap_or(AuditFilter::All);
    }
    AuditFilter::And(flat)
}

fn or_of(items: Vec<AuditFilter>) -> AuditFilter {
    let mut flat = Vec::new();
    for item in items {
        match item {
            AuditFilter::Or(inner) => flat.extend(inner),
            other => flat.push(other),
        }
    }
    if flat.len() <= 1 {
        return flat.pop().unwrap_or(AuditFilter::All);
    }
    AuditFilter::Or(flat)
}

#[cfg(test)]
mod tests {
    use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

    use tear_pbt::gens::{self, Arbitrary, Gen};

    use super::*;

    fn now() -> Timestamp {
        Timestamp::from_unix_timestamp(1_800_000_000).expect("valid timestamp")
    }

    fn choice<T: Clone + Send + Sync + 'static>(values: Vec<T>) -> Gen<T> {
        gens::one_of(values.into_iter().map(gens::constant))
    }

    fn text_char() -> Gen<char> {
        gens::one_of([
            gens::char_range('a'..='z'),
            gens::char_range('0'..='9'),
            choice(vec![
                ' ', '"', '\\', ':', '(', ')', '-', '*', 'é', '\n', '_', '.',
            ]),
        ])
    }

    fn word() -> Gen<String> {
        gens::vec(text_char(), 1..=8).map(|chars| chars.into_iter().collect::<String>())
    }

    fn text() -> Gen<String> {
        gens::frequency([
            (1, gens::constant("OR".to_owned())),
            (1, gens::constant(String::new())),
            (8, word()),
        ])
    }

    fn kind_pattern() -> Gen<KindPattern> {
        gens::one_of([
            choice(AuditKind::ALL.to_vec()).map(KindPattern::Exact),
            gens::tuple((
                choice(AuditKind::ALL.to_vec()),
                choice(vec![1_usize, 4, 7, 40]),
            ))
            .map(|(kind, length)| {
                let name = kind.as_str();
                KindPattern::Prefix(name[..length.min(name.len())].to_owned())
            }),
        ])
    }

    fn email_pattern() -> Gen<Pattern> {
        gens::vec(choice(vec!['a', 'b', '@', '.', '*']), 1..=6)
            .map(|chars| Pattern::parse(&chars.into_iter().collect::<String>()).expect("non-empty"))
    }

    fn ip_net() -> Gen<IpNet> {
        gens::tuple((u128::arbitrary(), bool::arbitrary(), u8::arbitrary())).map(
            |(bits, v4, prefix)| {
                let (addr, length): (IpAddr, u8) = if v4 {
                    (IpAddr::V4(Ipv4Addr::from(bits as u32)), 32)
                } else {
                    (IpAddr::V6(Ipv6Addr::from(bits)), 128)
                };
                IpNet::new(addr, prefix % (length + 1)).expect("prefix within the family")
            },
        )
    }

    fn timestamp() -> Gen<Timestamp> {
        i32::arbitrary()
            .map(|secs| Timestamp::from_unix_timestamp(i64::from(secs)).expect("within range"))
    }

    fn secret() -> Gen<SecretName> {
        gens::vec(choice(vec!['a', '0', '-', '_']), 0..=6).map(|chars| {
            SecretName::parse(format!("s{}", chars.into_iter().collect::<String>()))
                .expect("valid name")
        })
    }

    fn term() -> Gen<Term> {
        gens::one_of([
            kind_pattern().map(Term::Kind),
            choice(OutcomeKind::ALL.to_vec()).map(Term::Outcome),
            word().map(Term::Actor),
            word().map(Term::ActorProvider),
            word().map(Term::ActorSubject),
            email_pattern().map(Term::ActorEmail),
            choice(ActorKind::ALL.to_vec()).map(Term::ActorKind),
            choice(Credential::ALL.to_vec()).map(Term::Credential),
            word().map(|label| Term::Device(DeviceId::from_label(&label))),
            choice(vec![DevicePlatform::Android, DevicePlatform::Apple]).map(Term::Platform),
            word().map(|label| Term::Deployment(DeploymentId::from_label(&label))),
            word().map(|label| Term::Command(CommandId::from_label(&label))),
            secret().map(Term::Secret),
            ip_net().map(Term::Ip),
            word().map(|country| Term::Country(country.to_ascii_uppercase())),
            timestamp().map(Term::After),
            timestamp().map(Term::Before),
            text().map(Term::Text),
        ])
    }

    fn filter(depth: u8) -> Gen<AuditFilter> {
        if depth == 0 {
            return term().map(AuditFilter::Term);
        }
        gens::one_of([
            term().map(AuditFilter::Term),
            filter(depth - 1).map(|inner| AuditFilter::Not(Box::new(inner))),
            gens::vec(filter(depth - 1), 2..=3).map(and_of),
            gens::vec(filter(depth - 1), 2..=3).map(or_of),
        ])
    }

    impl Arbitrary for AuditFilter {
        fn arbitrary() -> Gen<Self> {
            gens::frequency([(1, gens::constant(AuditFilter::All)), (8, filter(3))])
        }
    }

    fn term_count(filter: &AuditFilter) -> usize {
        match filter {
            AuditFilter::All => 0,
            AuditFilter::And(filters) | AuditFilter::Or(filters) => {
                filters.iter().map(term_count).sum()
            }
            AuditFilter::Not(inner) => term_count(inner),
            AuditFilter::Term(_) => 1,
        }
    }

    #[tear_pbt::test]
    fn a_filter_prints_to_a_query_that_parses_back(filter: AuditFilter) {
        let printed = filter.to_string();
        assert_eq!(parse(&printed, now()), Ok(filter));
    }

    #[tear_pbt::test]
    fn a_filter_round_trips_through_json(filter: AuditFilter) {
        let json = serde_json::to_value(&filter).expect("serialise");
        let back: AuditFilter = serde_json::from_value(json).expect("deserialise");
        assert_eq!(back, filter);
    }

    #[tear_pbt::test]
    fn parsing_any_text_never_panics_and_keeps_within_the_limits(input: String) {
        if let Ok(filter) = parse(&input, now()) {
            assert!(input.len() <= MAX_QUERY_BYTES);
            assert!(term_count(&filter) <= MAX_TERMS);
        }
        if input.len() > MAX_QUERY_BYTES {
            assert!(parse(&input, now()).is_err());
        }
    }

    #[tear_pbt::test]
    fn queries_stop_at_the_term_limit(count: u8) {
        let count = usize::from(count % 100) + 1;
        let query = vec!["x"; count].join(" ");
        assert_eq!(parse(&query, now()).is_ok(), count <= MAX_TERMS);
    }

    #[test]
    fn and_binds_tighter_than_or() {
        let parsed = parse("kind:device.sync lock OR outcome:failure", now()).expect("valid");
        assert_eq!(
            parsed,
            AuditFilter::Or(vec![
                AuditFilter::And(vec![
                    AuditFilter::Term(Term::Kind(KindPattern::Exact(AuditKind::DeviceSync))),
                    AuditFilter::Term(Term::Text("lock".to_owned())),
                ]),
                AuditFilter::Term(Term::Outcome(OutcomeKind::Failure)),
            ])
        );
    }

    #[test]
    fn unknown_keys_and_kinds_suggest_the_closest_spelling() {
        let key = parse("knd:x", now()).expect_err("unknown key");
        assert_eq!(key.suggestion.as_deref(), Some("kind"));
        let kind = parse("kind:device.sycn", now()).expect_err("unknown kind");
        assert_eq!(kind.suggestion.as_deref(), Some("device.sync"));
    }

    #[test]
    fn relative_times_count_back_from_now() {
        assert_eq!(
            parse("after:-24h", now()),
            Ok(AuditFilter::Term(Term::After(now().add_seconds(-86_400))))
        );
    }
}
