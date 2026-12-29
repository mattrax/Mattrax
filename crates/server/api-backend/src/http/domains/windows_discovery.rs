//! Windows MDM enrollment discovery. Windows clients GET `Discovery.svc` to check the
//! host answers, then POST a SOAP 1.2 `DiscoverRequest` naming the user's email address.
//!
//! The parse and the responses are pure: bytes in, values out. The shell resolves the
//! tenant from the request host, then from the email domain. Windows enrollment itself
//! doesn't exist yet, so a resolved tenant gets a fault saying so.

use std::borrow::Cow;
use std::sync::Arc;

use http::StatusCode;
use mttx_config_schema::normalise_hostname;
use mttx_domain::Tenant;
use quick_xml::NsReader;
use quick_xml::events::{BytesRef, Event};
use quick_xml::name::ResolveResult;
use ruse::{Body, Endpoint, ErasedEndpoint, Input, Response, Responses, status};
use ruse_openapi::OpenAPI;

use crate::http_util::{build, problem_body};
use crate::net::hosts::{HostKind, normalise_host};
use crate::state::ApiState;

pub const DISCOVERY_PATH: &str = "/EnrollmentServer/Discovery.svc";

/// The largest `DiscoverRequest` accepted. Real requests are a few hundred bytes.
pub const MAX_REQUEST_BYTES: usize = 64 * 1024;

const SOAP_ENVELOPE: &str = "http://www.w3.org/2003/05/soap-envelope";
const ADDRESSING: &str = "http://www.w3.org/2005/08/addressing";
const ENROLLMENT: &str = "http://schemas.microsoft.com/windows/management/2012/01/enrollment/";
const FAULT_ACTION: &str = "http://www.w3.org/2005/08/addressing/soap/fault";
const SOAP_CONTENT_TYPE: &str = "application/soap+xml; charset=utf-8";

const MESSAGE_ID_PATH: [(&str, &str); 3] = [
    (SOAP_ENVELOPE, "Envelope"),
    (SOAP_ENVELOPE, "Header"),
    (ADDRESSING, "MessageID"),
];
const EMAIL_PATH: [(&str, &str); 5] = [
    (SOAP_ENVELOPE, "Envelope"),
    (SOAP_ENVELOPE, "Body"),
    (ENROLLMENT, "Discover"),
    (ENROLLMENT, "request"),
    (ENROLLMENT, "EmailAddress"),
];

const UNAVAILABLE: &str = "Windows enrollment isn't available on this Mattrax server yet.";
const NO_TENANT: &str = "No Mattrax tenant enrolls devices for this domain.";
const MALFORMED: &str = "The discovery request isn't a valid DiscoverRequest.";

/// The parts of a `DiscoverRequest` the server answers with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiscoverRequest {
    pub message_id: Option<String>,
    pub email: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Field {
    MessageId,
    Email,
}

/// The fields of a SOAP 1.2 `DiscoverRequest`, matched by namespace. `None` when the
/// bytes aren't well-formed XML or carry no `EmailAddress` where Windows puts it.
pub fn parse_discover(body: &[u8]) -> Option<DiscoverRequest> {
    let mut reader = NsReader::from_reader(body);
    reader.config_mut().trim_text(true);
    let mut buf = Vec::new();
    let mut stack: Vec<(String, String)> = Vec::new();
    let mut message_id = None;
    let mut email = None;
    let mut text: Option<String> = None;
    loop {
        let (resolved, event) = reader.read_resolved_event_into(&mut buf).ok()?;
        match event {
            Event::Start(start) => {
                stack.push(element(&resolved, start.local_name().into_inner()));
                if field_at(&stack).is_some() {
                    text = Some(String::new());
                }
            }
            Event::Empty(start) => {
                stack.push(element(&resolved, start.local_name().into_inner()));
                if let Some(field) = field_at(&stack) {
                    store(field, String::new(), &mut message_id, &mut email);
                }
                stack.pop();
            }
            Event::Text(content) => {
                if let Some(text) = text.as_mut() {
                    text.push_str(&content.xml10_content());
                }
            }
            Event::GeneralRef(reference) => {
                if let (Some(text), Some(resolved)) = (text.as_mut(), resolve_reference(&reference))
                {
                    text.push_str(&resolved);
                }
            }
            Event::End(_) => {
                if let (Some(value), Some(field)) = (text.take(), field_at(&stack)) {
                    store(field, value, &mut message_id, &mut email);
                }
                stack.pop();
            }
            Event::Eof => break,
            _ => {}
        }
        buf.clear();
    }
    Some(DiscoverRequest {
        message_id: message_id.filter(|id| !id.is_empty()),
        email: email?,
    })
}

/// The text a character or predefined entity reference stands for.
fn resolve_reference(reference: &BytesRef<'_>) -> Option<String> {
    let name = reference.xml10_content();
    quick_xml::escape::unescape(&format!("&{name};"))
        .ok()
        .map(Cow::into_owned)
}

fn element(resolved: &ResolveResult<'_>, local: &str) -> (String, String) {
    let namespace = match resolved {
        ResolveResult::Bound(namespace) => namespace.0.to_owned(),
        ResolveResult::Unbound | ResolveResult::Unknown(_) => String::new(),
    };
    (namespace, local.to_owned())
}

fn field_at(stack: &[(String, String)]) -> Option<Field> {
    if matches_path(stack, &MESSAGE_ID_PATH) {
        Some(Field::MessageId)
    } else if matches_path(stack, &EMAIL_PATH) {
        Some(Field::Email)
    } else {
        None
    }
}

fn matches_path(stack: &[(String, String)], path: &[(&str, &str)]) -> bool {
    stack.len() == path.len()
        && stack
            .iter()
            .zip(path)
            .all(|((namespace, local), (expected_ns, expected))| {
                namespace == expected_ns && local == expected
            })
}

fn store(field: Field, value: String, message_id: &mut Option<String>, email: &mut Option<String>) {
    let value = value.trim().to_owned();
    match field {
        Field::MessageId => *message_id = Some(value),
        Field::Email => *email = Some(value),
    }
}

/// The domain of an email address, normalised. `None` for a `domain\user` name or
/// anything without an `@` and a valid hostname after it.
pub fn email_domain(email: &str) -> Option<String> {
    let (_, domain) = email.trim().rsplit_once('@')?;
    normalise_hostname(domain)
}

/// Whether a resolved tenant was found for a discovery request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// A tenant resolved, so this server is the one the device should enroll with, but
    /// it can't enroll Windows devices yet.
    TenantFound,
    /// No tenant enrolls devices for the host or the email domain.
    NoTenant,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FaultCode {
    Receiver,
    Sender,
}

impl FaultCode {
    fn value(self) -> &'static str {
        match self {
            Self::Receiver => "s:Receiver",
            Self::Sender => "s:Sender",
        }
    }
}

/// The SOAP 1.2 fault envelope. Every interpolated text is escaped; the request's
/// MessageID is echoed as `a:RelatesTo` when it had one.
fn fault_envelope(code: FaultCode, reason: &str, message_id: Option<&str>) -> String {
    let relates_to = message_id
        .map(|id| format!("<a:RelatesTo>{}</a:RelatesTo>", escape_text(id)))
        .unwrap_or_default();
    format!(
        concat!(
            r#"<?xml version="1.0" encoding="utf-8"?>"#,
            r#"<s:Envelope xmlns:s="{envelope}" xmlns:a="{addressing}">"#,
            r#"<s:Header><a:Action s:mustUnderstand="1">{action}</a:Action>{relates_to}</s:Header>"#,
            r#"<s:Body><s:Fault><s:Code><s:Value>{code}</s:Value></s:Code>"#,
            r#"<s:Reason><s:Text xml:lang="en-US">{reason}</s:Text></s:Reason>"#,
            r#"</s:Fault></s:Body></s:Envelope>"#,
        ),
        envelope = SOAP_ENVELOPE,
        addressing = ADDRESSING,
        action = FAULT_ACTION,
        relates_to = relates_to,
        code = code.value(),
        reason = escape_text(reason),
    )
}

/// Escapes text for element content: `&`, `<` and `>`.
fn escape_text(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// The answer to a well-formed discovery request: a SOAP fault, `500` either way.
pub fn discovery_response(outcome: Outcome, message_id: Option<&str>) -> http::Response<Body> {
    let (code, reason) = match outcome {
        Outcome::TenantFound => (FaultCode::Receiver, UNAVAILABLE),
        Outcome::NoTenant => (FaultCode::Sender, NO_TENANT),
    };
    soap_response(
        StatusCode::INTERNAL_SERVER_ERROR,
        fault_envelope(code, reason, message_id),
    )
}

/// The answer to a body that isn't a `DiscoverRequest`.
pub fn malformed_response() -> http::Response<Body> {
    soap_response(
        StatusCode::BAD_REQUEST,
        fault_envelope(FaultCode::Sender, MALFORMED, None),
    )
}

/// The answer to `GET Discovery.svc`: an empty page, which Windows fetches to check
/// the host answers before it posts.
pub fn probe_response() -> http::Response<Body> {
    build(
        StatusCode::OK,
        &[
            ("content-type", "text/html"),
            ("content-length", "0"),
            ("cache-control", "no-store"),
        ],
        Body::empty(),
    )
}

fn soap_response(status: StatusCode, envelope: String) -> http::Response<Body> {
    let bytes = envelope.into_bytes();
    let length = bytes.len().to_string();
    build(
        status,
        &[
            ("content-type", SOAP_CONTENT_TYPE),
            ("content-length", &length),
            ("cache-control", "no-store"),
        ],
        bytes,
    )
}

fn problem_response(status: StatusCode, code: &str, detail: &str) -> http::Response<Body> {
    let bytes =
        serde_json::to_vec(&problem_body(status, code, detail)).unwrap_or_else(|_| b"{}".to_vec());
    build(
        status,
        &[
            ("content-type", "application/problem+json"),
            ("cache-control", "no-store"),
        ],
        bytes,
    )
}

/// The `GET` and `POST` routes for Windows discovery.
pub fn routes(state: Arc<ApiState>) -> Vec<ErasedEndpoint> {
    let probe = Endpoint::<Input, Response<status::Code<200>, Body>>::get(
        "getWindowsDiscovery",
        DISCOVERY_PATH,
    )
    .annotate(OpenAPI::Exclude(true))
    .handle(|_request| async move { Ok::<_, ruse::Errors<()>>(Responses::raw(probe_response())) });
    let discover = Endpoint::<Input<(), (), (), Body>, Response<status::Code<200>, Body>>::post(
        "postWindowsDiscovery",
        DISCOVERY_PATH,
    )
    .annotate(OpenAPI::Exclude(true))
    .handle(move |request| {
        let state = Arc::clone(&state);
        async move {
            let host = request_host(request.raw());
            let mut payload = request.payload;
            let response = match read_capped(&mut payload).await {
                Ok(body) => discover_response(&state, &host, &body).await,
                Err(ReadError::TooLarge) => problem_response(
                    StatusCode::PAYLOAD_TOO_LARGE,
                    "request-too-large",
                    "the discovery request is larger than 64 KiB",
                ),
                Err(ReadError::Failed) => malformed_response(),
            };
            Ok::<_, ruse::Errors<()>>(Responses::raw(response))
        }
    });
    vec![probe, discover]
}

/// The host a request names: its `Host` header, else the URI's authority.
fn request_host(parts: &http::request::Parts) -> String {
    parts
        .headers
        .get(http::header::HOST)
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned)
        .or_else(|| {
            parts
                .uri
                .authority()
                .map(|authority| authority.as_str().to_owned())
        })
        .unwrap_or_default()
}

enum ReadError {
    TooLarge,
    Failed,
}

async fn read_capped(payload: &mut Body) -> Result<Vec<u8>, ReadError> {
    let mut bytes = Vec::new();
    while let Some(chunk) = payload.chunk().await {
        let chunk = chunk.map_err(|_| ReadError::Failed)?;
        if bytes.len() + chunk.len() > MAX_REQUEST_BYTES {
            return Err(ReadError::TooLarge);
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

async fn discover_response(state: &ApiState, host: &str, body: &[u8]) -> http::Response<Body> {
    let Some(request) = parse_discover(body) else {
        return malformed_response();
    };
    let message_id = request.message_id.as_deref();
    match resolve(state, host, &request.email).await {
        Ok(Some(_)) => discovery_response(Outcome::TenantFound, message_id),
        Ok(None) => discovery_response(Outcome::NoTenant, message_id),
        Err(error) => problem_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal-error",
            &error.to_string(),
        ),
    }
}

/// The tenant for a discovery request: the one the request host names, else the one
/// whose domain is the email address's domain.
async fn resolve(
    state: &ApiState,
    host: &str,
    email: &str,
) -> Result<Option<Tenant>, mttx_depot::Error> {
    let by_host = match state.hosts().classify(&normalise_host(host)) {
        HostKind::Tenant(id) => state.store.depot.tenant_get(&id).await?,
        HostKind::Other(name) => state.store.depot.tenant_find_by_host(&name).await?,
        HostKind::Public => None,
    };
    if by_host.is_some() {
        return Ok(by_host);
    }
    match email_domain(email) {
        Some(domain) => state.store.depot.tenant_find_by_domain(&domain).await,
        None => Ok(None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The DiscoverRequest from Microsoft's "On-premises authentication device enrollment" page.
    const MICROSOFT_REQUEST: &str = r#"<?xml version="1.0"?>
<s:Envelope xmlns:a="http://www.w3.org/2005/08/addressing"
   xmlns:s="http://www.w3.org/2003/05/soap-envelope">
  <s:Header>
    <a:Action s:mustUnderstand="1">
      http://schemas.microsoft.com/windows/management/2012/01/enrollment/IDiscoveryService/Discover
    </a:Action>
    <a:MessageID>urn:uuid: 748132ec-a575-4329-b01b-6171a9cf8478</a:MessageID>
    <a:ReplyTo>
      <a:Address>http://www.w3.org/2005/08/addressing/anonymous</a:Address>
    </a:ReplyTo>
    <a:To s:mustUnderstand="1">
      https://ENROLLTEST.CONTOSO.COM/EnrollmentServer/Discovery.svc
    </a:To>
  </s:Header>
  <s:Body>
    <Discover xmlns="http://schemas.microsoft.com/windows/management/2012/01/enrollment/">
      <request xmlns:i="http://www.w3.org/2001/XMLSchema-instance">
        <EmailAddress>user@contoso.com</EmailAddress>
        <OSEdition>3</OSEdition>
        <RequestVersion>3.0</RequestVersion>
        <DeviceType>WindowsPhone</DeviceType>
        <ApplicationVersion>10.0.0.0</ApplicationVersion>
        <AuthPolicies>
           <AuthPolicy>OnPremise</AuthPolicy>
        </AuthPolicies>
      </request>
    </Discover>
  </s:Body>
</s:Envelope>"#;

    #[test]
    fn parses_microsoft_discover_request() {
        let parsed = parse_discover(MICROSOFT_REQUEST.as_bytes()).expect("valid request");
        assert_eq!(
            parsed,
            DiscoverRequest {
                message_id: Some("urn:uuid: 748132ec-a575-4329-b01b-6171a9cf8478".to_owned()),
                email: "user@contoso.com".to_owned(),
            }
        );
    }

    #[test]
    fn email_and_message_id_are_trimmed() {
        let body = MICROSOFT_REQUEST
            .replace(
                "<EmailAddress>user@contoso.com</EmailAddress>",
                "<EmailAddress>\n   User@Contoso.com  \n</EmailAddress>",
            )
            .replace(
                "<a:MessageID>urn:uuid: 748132ec-a575-4329-b01b-6171a9cf8478</a:MessageID>",
                "<a:MessageID>\n  urn:uuid:abc\n</a:MessageID>",
            );
        let parsed = parse_discover(body.as_bytes()).expect("valid request");
        assert_eq!(parsed.email, "User@Contoso.com");
        assert_eq!(parsed.message_id.as_deref(), Some("urn:uuid:abc"));
    }

    #[test]
    fn elements_must_be_in_the_enrollment_namespace() {
        let body = MICROSOFT_REQUEST.replace(
            r#"<Discover xmlns="http://schemas.microsoft.com/windows/management/2012/01/enrollment/">"#,
            r#"<Discover xmlns="urn:other">"#,
        );
        assert_eq!(parse_discover(body.as_bytes()), None);
    }

    #[test]
    fn a_request_without_an_email_address_is_refused() {
        let body = MICROSOFT_REQUEST.replace("<EmailAddress>user@contoso.com</EmailAddress>", "");
        assert_eq!(parse_discover(body.as_bytes()), None);
    }

    #[test]
    fn entities_in_the_message_id_are_resolved() {
        let body = MICROSOFT_REQUEST.replace(
            "urn:uuid: 748132ec-a575-4329-b01b-6171a9cf8478",
            "urn:a&amp;b&#x41;",
        );
        let parsed = parse_discover(body.as_bytes()).expect("valid request");
        assert_eq!(parsed.message_id.as_deref(), Some("urn:a&bA"));
    }

    #[test]
    fn malformed_xml_is_refused() {
        assert_eq!(parse_discover(b"not xml at all"), None);
        assert_eq!(parse_discover(&MICROSOFT_REQUEST.as_bytes()[..200]), None);
        assert_eq!(parse_discover(b""), None);
    }

    #[test]
    fn email_domains_are_normalised() {
        assert_eq!(
            email_domain("user@Contoso.com."),
            Some("contoso.com".to_owned())
        );
        assert_eq!(
            email_domain("  user@acme.example "),
            Some("acme.example".to_owned())
        );
        assert_eq!(email_domain("CONTOSO\\user"), None);
        assert_eq!(email_domain("user@"), None);
    }

    #[test]
    fn the_echoed_message_id_is_escaped() {
        let hostile = r#"urn:uuid:<a&"'>"#;
        let envelope = fault_envelope(FaultCode::Sender, NO_TENANT, Some(hostile));
        let mut reader = NsReader::from_reader(envelope.as_bytes());
        let mut buf = Vec::new();
        let mut echoed = None;
        let mut in_relates = false;
        loop {
            match reader.read_event_into(&mut buf).expect("well-formed fault") {
                Event::Start(start) if start.local_name().into_inner() == "RelatesTo" => {
                    in_relates = true;
                }
                Event::Text(content) if in_relates => {
                    echoed
                        .get_or_insert_with(String::new)
                        .push_str(&content.xml10_content());
                }
                Event::GeneralRef(reference) if in_relates => {
                    echoed
                        .get_or_insert_with(String::new)
                        .push_str(&resolve_reference(&reference).expect("known reference"));
                }
                Event::End(end) if end.local_name().into_inner() == "RelatesTo" => {
                    in_relates = false;
                }
                Event::Eof => break,
                _ => {}
            }
            buf.clear();
        }
        assert_eq!(echoed.as_deref(), Some(hostile));
    }

    #[test]
    fn the_reason_is_escaped_and_relates_to_is_omitted_without_a_message_id() {
        let envelope = fault_envelope(FaultCode::Receiver, "a < b & c", None);
        assert!(envelope.contains("a &lt; b &amp; c"));
        assert!(!envelope.contains("RelatesTo"));
    }
}
