use std::collections::VecDeque;
use std::convert::Infallible;
use std::sync::{Arc, Mutex};

use bytes::Bytes;
use http::{HeaderMap, Method, StatusCode};
use http_body_util::{BodyExt as _, Full};
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper_util::rt::TokioIo;

/// A request received by a [`FakeHttp`] server.
#[derive(Clone, Debug)]
pub struct RecordedRequest {
    pub method: Method,
    /// Path and query.
    pub path: String,
    pub headers: HeaderMap,
    pub body: Bytes,
}

impl RecordedRequest {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name).and_then(|value| value.to_str().ok())
    }

    pub fn json(&self) -> serde_json::Value {
        serde_json::from_slice(&self.body).expect("request body is JSON")
    }
}

/// A canned response from a [`FakeHttp`] server.
#[derive(Clone, Debug)]
pub struct FakeResponse {
    pub status: StatusCode,
    pub headers: Vec<(String, String)>,
    pub body: Bytes,
}

impl FakeResponse {
    pub fn status(status: StatusCode) -> Self {
        Self {
            status,
            headers: Vec::new(),
            body: Bytes::new(),
        }
    }

    pub fn json(status: StatusCode, body: &serde_json::Value) -> Self {
        Self {
            status,
            headers: vec![("content-type".to_owned(), "application/json".to_owned())],
            body: Bytes::from(body.to_string()),
        }
    }

    pub fn header(mut self, name: &str, value: &str) -> Self {
        self.headers.push((name.to_owned(), value.to_owned()));
        self
    }
}

struct Inner {
    requests: Vec<RecordedRequest>,
    queued: VecDeque<FakeResponse>,
    fallback: FakeResponse,
}

/// A local HTTP/1.1 server standing in for an upstream service such as APNs
/// or the Mattrax signing service. It records each request and answers with
/// queued responses in order, then with the fallback response (`200` with an
/// empty body unless changed). The server stops when dropped.
pub struct FakeHttp {
    url: String,
    inner: Arc<Mutex<Inner>>,
    task: tokio::task::JoinHandle<()>,
}

impl FakeHttp {
    pub async fn start() -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind fake http server");
        let url = format!("http://{}", listener.local_addr().expect("local addr"));
        let inner = Arc::new(Mutex::new(Inner {
            requests: Vec::new(),
            queued: VecDeque::new(),
            fallback: FakeResponse::status(StatusCode::OK),
        }));
        let shared = Arc::clone(&inner);
        let task = tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let shared = Arc::clone(&shared);
                tokio::spawn(async move {
                    let service =
                        service_fn(move |request: hyper::Request<hyper::body::Incoming>| {
                            let shared = Arc::clone(&shared);
                            async move {
                                let (parts, body) = request.into_parts();
                                let body = body
                                    .collect()
                                    .await
                                    .map(|b| b.to_bytes())
                                    .unwrap_or_default();
                                let reply = {
                                    let mut inner = shared.lock().expect("fake http lock");
                                    inner.requests.push(RecordedRequest {
                                        method: parts.method,
                                        path: parts
                                            .uri
                                            .path_and_query()
                                            .map(ToString::to_string)
                                            .unwrap_or_default(),
                                        headers: parts.headers,
                                        body,
                                    });
                                    inner
                                        .queued
                                        .pop_front()
                                        .unwrap_or_else(|| inner.fallback.clone())
                                };
                                let mut response = hyper::Response::new(Full::new(reply.body));
                                *response.status_mut() = reply.status;
                                for (name, value) in &reply.headers {
                                    response.headers_mut().append(
                                        http::HeaderName::from_bytes(name.as_bytes())
                                            .expect("header name"),
                                        http::HeaderValue::from_str(value).expect("header value"),
                                    );
                                }
                                Ok::<_, Infallible>(response)
                            }
                        });
                    let _ = http1::Builder::new()
                        .serve_connection(TokioIo::new(stream), service)
                        .await;
                });
            }
        });
        Self { url, inner, task }
    }

    /// The base URL, such as `http://127.0.0.1:53121`.
    pub fn url(&self) -> &str {
        &self.url
    }

    /// Answer the next request with `response`. Queued responses are used in
    /// order.
    pub fn enqueue(&self, response: FakeResponse) {
        self.inner
            .lock()
            .expect("fake http lock")
            .queued
            .push_back(response);
    }

    /// Answer every request that has no queued response with `response`.
    pub fn set_fallback(&self, response: FakeResponse) {
        self.inner.lock().expect("fake http lock").fallback = response;
    }

    /// Every request received so far.
    pub fn requests(&self) -> Vec<RecordedRequest> {
        self.inner.lock().expect("fake http lock").requests.clone()
    }
}

impl Drop for FakeHttp {
    fn drop(&mut self) {
        self.task.abort();
    }
}
