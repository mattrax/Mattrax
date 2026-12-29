//! Small helpers shared by the HTTP handlers.

use mttx_api::Problem;
use ruse::{Body, Errors, StatusCode};
use serde::Serialize;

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
        self.map_err(internal)
    }
}

pub fn bad_request<L: ruse::ResponseSet>(code: &str, detail: impl Into<String>) -> Errors<L> {
    problem(StatusCode::BAD_REQUEST, code, detail)
}

pub fn unauthorized_code<L: ruse::ResponseSet>(code: &str, detail: impl Into<String>) -> Errors<L> {
    problem(StatusCode::UNAUTHORIZED, code, detail)
}

pub fn forbidden<L: ruse::ResponseSet>(code: &str, detail: impl Into<String>) -> Errors<L> {
    problem(StatusCode::FORBIDDEN, code, detail)
}

pub fn problem_with<L: ruse::ResponseSet>(problem: Problem, headers: &[(&str, &str)]) -> Errors<L> {
    let status = StatusCode::from_u16(problem.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    let body = serde_json::to_vec(&problem).unwrap_or_else(|_| b"{}".to_vec());
    let headers = [&[("content-type", "application/problem+json")], headers].concat();
    Errors::raw(build(status, &headers, body))
}

pub fn problem<L: ruse::ResponseSet>(
    status: StatusCode,
    code: &str,
    detail: impl Into<String>,
) -> Errors<L> {
    problem_with(Problem::new(status, code, detail), &[])
}

/// A 401 problem with a Bearer challenge.
pub fn unauthorized<L: ruse::ResponseSet>(detail: impl Into<String>) -> Errors<L> {
    problem_with(
        Problem::new(StatusCode::UNAUTHORIZED, "unauthorized", detail),
        &[("www-authenticate", "DPoP")],
    )
}

/// A 500 problem for an unexpected infrastructure error.
pub fn internal<L: ruse::ResponseSet>(error: impl std::fmt::Display) -> Errors<L> {
    problem(
        StatusCode::INTERNAL_SERVER_ERROR,
        "internal-error",
        error.to_string(),
    )
}

/// A 404 problem for a missing or inaccessible tenant.
pub fn tenant_not_found<L: ruse::ResponseSet>() -> Errors<L> {
    problem(
        StatusCode::NOT_FOUND,
        "tenant-not-found",
        "tenant not found",
    )
}

pub fn json_response<T: Serialize>(status: StatusCode, value: &T) -> http::Response<Body> {
    let body = serde_json::to_vec(value).unwrap_or_else(|_| b"{}".to_vec());
    build(status, &[("content-type", "application/json")], body)
}

pub fn internal_problem(error: impl std::fmt::Display) -> Problem {
    Problem::new(
        StatusCode::INTERNAL_SERVER_ERROR,
        "internal-error",
        error.to_string(),
    )
}

pub(crate) fn tenant_not_found_problem() -> Problem {
    Problem::new(
        StatusCode::NOT_FOUND,
        "tenant-not-found",
        "tenant not found",
    )
}

/// Helper to turn a list of config issues into a 422 problem.
pub fn invalid_config<L: ruse::ResponseSet>(issues: Vec<mttx_api::Issue>) -> Errors<L> {
    problem_with(
        Problem::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "invalid-config",
            "the configuration is invalid",
        )
        .with_issues(issues),
        &[],
    )
}
