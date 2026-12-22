//! Small helpers shared by the HTTP handlers.

use ruse::{Body, Errors, StatusCode};

/// Read an environment variable, trimmed, treating an empty value as unset.
pub(crate) fn env_trimmed(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}

/// Build a raw response. A header that does not parse yields an empty `200`.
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

/// An RFC 9457 problem body for raw handlers that do not use [`mttx_api::Problem`].
pub(crate) fn problem_body(status: StatusCode, code: &str, detail: &str) -> serde_json::Value {
    serde_json::json!({
        "type": format!("about:blank#{code}"),
        "title": status.canonical_reason().unwrap_or("Error"),
        "status": status.as_u16(),
        "code": code,
        "detail": detail,
    })
}

/// Map an unexpected infrastructure error to a `500 internal-error` problem.
pub(crate) trait OrInternal<T> {
    fn or_internal<L: ruse::ResponseSet>(self) -> Result<T, Errors<L>>;
}

impl<T, E: std::fmt::Display> OrInternal<T> for Result<T, E> {
    fn or_internal<L: ruse::ResponseSet>(self) -> Result<T, Errors<L>> {
        self.map_err(crate::auth::internal)
    }
}
