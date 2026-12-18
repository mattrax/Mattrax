//! Shared response, encoding and handler helpers.

use mttx_api::{Issue, Problem};
use ruse::{Body, StatusCode};
use serde::Serialize;

/// Wrap a handler body that needs shared server state.
macro_rules! with_state {
    ($state:expr, |$st:ident, $req:ident| $body:block) => {{
        let __state: ::std::sync::Arc<crate::state::ApiState> = $state;
        move |$req| { let $st = ::std::sync::Arc::clone(&__state);
            async move $body } }}; }
pub(crate) use with_state;

/// Collapse an internal result that already carries its response on both sides.
pub(crate) fn finish<T>(result: Result<T, T>) -> T {
    match result {
        Ok(value) | Err(value) => value,
    }
}

pub(crate) fn json_bytes<T: ?Sized + Serialize>(value: &T) -> Vec<u8> {
    serde_json::to_vec(value).unwrap_or_else(|_| b"{}".to_vec())
}

pub(crate) fn problem_bytes(status: StatusCode, code: &str, detail: impl Into<String>) -> Vec<u8> {
    json_bytes(&Problem::new(status, code, detail))
}

pub(crate) fn build(
    status: StatusCode,
    headers: &[(&str, &str)],
    body: impl Into<Body>,
) -> http::Response<Body> {
    let mut builder = http::Response::builder().status(status);
    for (name, value) in headers {
        builder = builder.header(*name, *value);
    }
    builder
        .body(body.into())
        .unwrap_or_else(|_| http::Response::new(Body::empty()))
}

pub(crate) fn text_response(
    status: StatusCode,
    content_type: &str,
    body: impl Into<Body>,
) -> http::Response<Body> {
    build(
        status,
        &[
            ("content-type", content_type),
            ("cache-control", "no-store"),
        ],
        body,
    )
}

/// A JSON response that must not be cached.
pub(crate) fn json_response<T: ?Sized + Serialize>(
    status: StatusCode,
    value: &T,
) -> http::Response<Body> {
    text_response(status, "application/json", json_bytes(value))
}

pub(crate) fn empty(status: StatusCode) -> http::Response<Body> {
    build(status, &[], ())
}

pub(crate) fn ok_empty() -> http::Response<Body> {
    empty(StatusCode::OK)
}

pub(crate) fn no_content() -> http::Response<Body> {
    empty(StatusCode::NO_CONTENT)
}

/// Decode percent-encoded text. When `plus_as_space` is set, `+` is a space
/// as in form encoding.
pub(crate) fn percent_decode(input: &str, plus_as_space: bool) -> Result<String, String> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'%' => {
                if index + 2 >= bytes.len() {
                    return Err("invalid percent encoding".to_owned());
                }
                let hex = &bytes[index + 1..index + 3];
                if !hex.iter().all(u8::is_ascii_hexdigit) {
                    return Err("invalid percent encoding".to_owned());
                }
                let hex =
                    std::str::from_utf8(hex).map_err(|_| "invalid percent encoding".to_owned())?;
                out.push(
                    u8::from_str_radix(hex, 16)
                        .map_err(|_| "invalid percent encoding".to_owned())?,
                );
                index += 3;
            }
            b'+' if plus_as_space => {
                out.push(b' ');
                index += 1;
            }
            byte => {
                out.push(byte);
                index += 1;
            }
        }
    }
    String::from_utf8(out).map_err(|_| "value is not UTF-8".to_owned())
}

/// Percent-encode text using the unreserved character set.
pub(crate) fn percent_encode(input: &str) -> String {
    let mut out = String::new();
    for byte in input.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(byte as char);
        } else {
            use std::fmt::Write as _;
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

/// Read a percent-decoded query parameter.
pub(crate) fn query_param(query: Option<&str>, name: &str) -> Option<String> {
    let query = query?;
    for pair in query.split('&') {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        if percent_decode(key, true).as_deref() == Ok(name) {
            return percent_decode(value, true).ok();
        }
    }
    None
}

/// Build a configuration issue.
pub(crate) fn issue(
    code: impl Into<String>,
    pointer: impl Into<String>,
    message: impl Into<String>,
) -> Issue {
    Issue {
        code: code.into(),
        pointer: pointer.into(),
        message: message.into(),
    }
}
