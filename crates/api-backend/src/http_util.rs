//! Shared response, encoding and handler helpers.

use mttx_api::{Issue, Problem};
use ruse::{Body, StatusCode};
use serde::Serialize;

/// Define a simple string-wrapping error type.
macro_rules! string_error {
    ($(#[$meta:meta])* $name:ident) => {
        $(#[$meta])*
        #[derive(Debug)]
        pub struct $name(String);

        impl $name {
            #[allow(dead_code)]
            fn new(message: impl Into<String>) -> Self {
                Self(message.into())
            }
        }

        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(&self.0)
            }
        }

        impl std::error::Error for $name {}
    };
}
pub(crate) use string_error;

/// Wrap a handler body that needs shared server state.
macro_rules! with_state {
    ($state:expr, |$st:ident, $req:ident| $body:block) => {{
        let __state: ::std::sync::Arc<crate::state::ApiState> = $state;
        move |$req| { let $st = ::std::sync::Arc::clone(&__state);
            async move $body } }}; }
pub(crate) use with_state;

macro_rules! scoped_route {
    ($name:ident => $endpoint:ident, $tag:ty, $layer:ident, $scope:ty, |$st:ident, $req:ident| $body:block) => {
        fn $name(state: ::std::sync::Arc<crate::state::ApiState>) -> ruse::Handled<$tag> {
            let layer = $layer::<$scope>::new(&state);
            $endpoint.handle_with(
                (layer,),
                $crate::http_util::with_state!(state, |$st, $req| $body),
            )
        }
    };
}
pub(crate) use scoped_route;

macro_rules! public_route {
    ($name:ident => $endpoint:ident, $tag:ty, |$st:ident, $req:ident| $body:block) => {
        fn $name(state: ::std::sync::Arc<crate::state::ApiState>) -> ruse::Handled<$tag> {
            $endpoint.handle_with(
                ($crate::auth::PublicLayer,),
                $crate::http_util::with_state!(state, |$st, $req| $body),
            )
        }
    };
}
pub(crate) use public_route;

macro_rules! bare_route {
    ($name:ident => $endpoint:ident, $tag:ty, |$st:ident, $req:ident| $body:block) => {
        fn $name(state: ::std::sync::Arc<crate::state::ApiState>) -> ruse::Handled<$tag> {
            $endpoint.handle($crate::http_util::with_state!(state, |$st, $req| $body))
        }
    };
}
pub(crate) use bare_route;

macro_rules! match_map {
    ($(#[$meta:meta])* $vis:vis fn $name:ident($arg:ident: $from:ty) -> $to:ty { $($pat:pat => $out:expr),+ $(,)? }) => {
        $(#[$meta])*
        $vis fn $name($arg: $from) -> $to {
            match $arg {
                $($pat => $out,)+
            }
        }
    };
}
pub(crate) use match_map;

macro_rules! impl_string_enum {
    ($ty:ident { $($variant:ident => $name:literal $(| $alias:literal)*),+ $(,)? }) => {
        impl $ty {
            pub fn as_str(self) -> &'static str {
                match self {
                    $(Self::$variant => $name,)+
                }
            }

            pub fn parse(value: &str) -> Option<Self> {
                match value {
                    $($name $(| $alias)* => Some(Self::$variant),)+
                    _ => None,
                }
            }
        }
    };
}
pub(crate) use impl_string_enum;

/// Read a trimmed, non-empty environment variable.
pub(crate) fn env_trimmed(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}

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

pub(crate) fn ok_text(content_type: &str, body: impl Into<Body>) -> http::Response<Body> {
    text_response(StatusCode::OK, content_type, body)
}

/// A response body builder shared by raw HTTP handlers.
pub(crate) trait JsonWire: Sized {
    fn write_json(status: StatusCode, body: Vec<u8>) -> http::Response<Self>;
}

impl JsonWire for Body {
    fn write_json(status: StatusCode, body: Vec<u8>) -> http::Response<Body> {
        text_response(status, "application/json", body)
    }
}

/// A JSON response that must not be cached.
pub(crate) fn json_response<B: JsonWire, T: ?Sized + Serialize>(
    status: StatusCode,
    value: &T,
) -> http::Response<B> {
    B::write_json(status, json_bytes(value))
}

pub(crate) fn ok<B: JsonWire, T: ?Sized + Serialize>(value: &T) -> http::Response<B> {
    json_response(StatusCode::OK, value)
}

pub(crate) fn created<B: JsonWire, T: ?Sized + Serialize>(value: &T) -> http::Response<B> {
    json_response(StatusCode::CREATED, value)
}

pub(crate) fn problem<B: JsonWire>(
    status: StatusCode,
    code: &str,
    detail: impl Into<String>,
) -> http::Response<B> {
    json_response(status, &Problem::new(status, code, detail))
}

macro_rules! problem_helpers {
    ($($name:ident => $status:ident),+ $(,)?) => {
        $(
            pub(crate) fn $name<B: JsonWire>(
                code: &str,
                detail: impl Into<String>,
            ) -> http::Response<B> {
                problem(StatusCode::$status, code, detail)
            }
        )+
    };
}
problem_helpers!(bad_request => BAD_REQUEST, unauthorized => UNAUTHORIZED, forbidden => FORBIDDEN, conflict => CONFLICT,
    gone => GONE, internal_code => INTERNAL_SERVER_ERROR, not_found => NOT_FOUND);

pub(crate) fn internal<B: JsonWire>(error: impl std::fmt::Display) -> http::Response<B> {
    problem(
        StatusCode::INTERNAL_SERVER_ERROR,
        "internal-error",
        error.to_string(),
    )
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

/// Map an infrastructure error into a handler problem.
pub(crate) trait MapDbError<T> {
    fn db<L: ruse::ResponseSet>(self) -> Result<T, ruse::Errors<L>>;
}

impl<T, E: std::fmt::Display> MapDbError<T> for Result<T, E> {
    fn db<L: ruse::ResponseSet>(self) -> Result<T, ruse::Errors<L>> {
        self.map_err(crate::auth::internal)
    }
}

/// Map an infrastructure error into a raw wire problem response.
pub(crate) trait MapWireError<T> {
    fn rdb<B: JsonWire>(self) -> Result<T, http::Response<B>>;
}

impl<T, E: std::fmt::Display> MapWireError<T> for Result<T, E> {
    fn rdb<B: JsonWire>(self) -> Result<T, http::Response<B>> {
        self.map_err(internal)
    }
}

/// Convert an error value to its display string.
pub(crate) trait MapToString<T> {
    fn string(self) -> Result<T, String>;
}

impl<T, E: std::fmt::Display> MapToString<T> for Result<T, E> {
    fn string(self) -> Result<T, String> {
        self.map_err(|error| error.to_string())
    }
}
