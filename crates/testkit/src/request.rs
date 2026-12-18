use bytes::Bytes;
use http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode};
use http_body_util::Full;
use serde::Serialize;
use serde::de::DeserializeOwned;

/// A request being built against a [`crate::TestServer`] router.
#[must_use = "call .send().await to run the request"]
pub struct TestRequest<'a> {
    router: &'a ruse::Router,
    method: Method,
    path: String,
    headers: HeaderMap,
    body: Bytes,
}

impl<'a> TestRequest<'a> {
    pub(crate) fn new(router: &'a ruse::Router, method: Method, path: String) -> Self {
        Self {
            router,
            method,
            path,
            headers: HeaderMap::new(),
            body: Bytes::new(),
        }
    }

    pub fn header(mut self, name: &str, value: impl AsRef<str>) -> Self {
        self.headers.append(
            HeaderName::from_bytes(name.as_bytes()).expect("header name"),
            HeaderValue::from_str(value.as_ref()).expect("header value"),
        );
        self
    }

    /// Send `Authorization: Bearer <token>`.
    pub fn bearer(self, token: &str) -> Self {
        self.header("authorization", format!("Bearer {token}"))
    }

    /// Send a JSON body.
    pub fn json(mut self, body: &impl Serialize) -> Self {
        self.body = Bytes::from(serde_json::to_vec(body).expect("serialize JSON body"));
        self.header("content-type", "application/json")
    }

    /// Send an `application/x-www-form-urlencoded` body.
    pub fn form(mut self, fields: &[(&str, &str)]) -> Self {
        let encoded = fields
            .iter()
            .map(|(key, value)| format!("{}={}", form_encode(key), form_encode(value)))
            .collect::<Vec<_>>()
            .join("&");
        self.body = Bytes::from(encoded);
        self.header("content-type", "application/x-www-form-urlencoded")
    }

    /// Send raw bytes as the body, without setting a content type.
    pub fn body(mut self, body: impl Into<Bytes>) -> Self {
        self.body = body.into();
        self
    }

    /// Send the request and assert it returned `status`.
    pub async fn status(self, status: StatusCode) -> TestResponse {
        self.send().await.assert_status(status)
    }

    /// Send the request and assert it succeeded with `200 OK`.
    pub async fn ok(self) -> TestResponse {
        self.status(StatusCode::OK).await
    }

    /// Send the request and assert it succeeded with `201 Created`.
    pub async fn created(self) -> TestResponse {
        self.status(StatusCode::CREATED).await
    }

    /// Send the request and assert it succeeded with `204 No Content`.
    pub async fn no_content(self) -> TestResponse {
        self.status(StatusCode::NO_CONTENT).await
    }

    /// Send the request, assert `status` and parse a JSON body.
    pub async fn json_status<T: DeserializeOwned>(self, status: StatusCode) -> T {
        self.status(status).await.json()
    }

    /// Send the request, assert `status` and return the JSON value.
    pub async fn value_status(self, status: StatusCode) -> serde_json::Value {
        self.status(status).await.json_value()
    }

    /// Send the request, assert it failed with `status` and `code`.
    pub async fn error(self, status: StatusCode, code: &str) -> TestResponse {
        self.send().await.assert_error(status, code)
    }

    pub async fn send(self) -> TestResponse {
        let mut builder = http::Request::builder()
            .method(self.method.clone())
            .uri(format!("http://mattrax.test{}", self.path));
        if let Some(headers) = builder.headers_mut() {
            *headers = self.headers;
        }
        let request = builder.body(Full::new(self.body)).expect("build request");
        let response = self.router.handle(request).await;
        let status = response.status();
        let headers = response.headers().clone();
        let body = response.into_body().collect().await.expect("read body");
        TestResponse {
            method: self.method,
            path: self.path,
            status,
            headers,
            body,
        }
    }
}

fn form_encode(value: &str) -> String {
    let mut out = String::new();
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char);
            }
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

/// A collected response. Assertion helpers include the request and body in
/// their failure message.
#[derive(Debug)]
pub struct TestResponse {
    pub method: Method,
    pub path: String,
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub body: Bytes,
}

impl TestResponse {
    /// Fail unless the response is `200 OK`.
    #[track_caller]
    pub fn ok(self) -> Self {
        self.assert_status(StatusCode::OK)
    }

    /// Fail unless the response is `201 Created`.
    #[track_caller]
    pub fn created(self) -> Self {
        self.assert_status(StatusCode::CREATED)
    }

    /// Fail unless the response is `204 No Content`.
    #[track_caller]
    pub fn no_content(self) -> Self {
        self.assert_status(StatusCode::NO_CONTENT)
    }

    /// Fail unless the response has `status`.
    #[track_caller]
    pub fn assert_status(self, status: StatusCode) -> Self {
        assert_eq!(
            self.status,
            status,
            "{} {} returned {}: {}",
            self.method,
            self.path,
            self.status,
            self.text()
        );
        self
    }

    /// Fail unless the response has `status` and a problem body with
    /// `"code": code`.
    #[track_caller]
    pub fn assert_error(self, status: StatusCode, code: &str) -> Self {
        let response = self.assert_status(status);
        let body = response.json_value();
        assert_eq!(
            body.get("code").and_then(|value| value.as_str()),
            Some(code),
            "{} {} returned the wrong error: {body}",
            response.method,
            response.path
        );
        response
    }

    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }

    #[track_caller]
    pub fn json<T: DeserializeOwned>(&self) -> T {
        serde_json::from_slice(&self.body).unwrap_or_else(|error| {
            panic!(
                "{} {} returned invalid JSON ({error}): {}",
                self.method,
                self.path,
                self.text()
            )
        })
    }

    #[track_caller]
    pub fn json_value(&self) -> serde_json::Value {
        self.json()
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name).and_then(|value| value.to_str().ok())
    }

    /// Every `Set-Cookie` header as `name=value`, without attributes.
    pub fn cookies(&self) -> Vec<String> {
        self.headers
            .get_all(http::header::SET_COOKIE)
            .iter()
            .filter_map(|value| value.to_str().ok())
            .filter_map(|value| value.split(';').next())
            .map(|pair| pair.trim().to_owned())
            .collect()
    }

    /// The value of the cookie `name` set by this response.
    pub fn cookie(&self, name: &str) -> Option<String> {
        self.cookies().into_iter().find_map(|pair| {
            let (key, value) = pair.split_once('=')?;
            (key == name).then(|| value.to_owned())
        })
    }
}
