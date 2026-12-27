//! The DNS-over-HTTPS resolver and the web pages a server reaches from memory, such as a DNS
//! provider's Domain Connect settings. Every other request goes to the test world's egress.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use bytes::Bytes;
use http::{HeaderMap, StatusCode};
use mttx_egress::{ConnectFuture, Egress, Policy, Request, Response, SendFuture, WebSocketRequest};
use serde_json::{Value, json};
use url::Url;

/// The DNS-over-HTTPS endpoint a test server queries.
pub const DNS_URL: &str = "https://dns.mattrax.test/dns-query";

const DNS_HOST: &str = "dns.mattrax.test";

/// The answers and pages a test server's web requests get. Share one with
/// [`TestServer::web`](crate::TestServer::web) to change them after the server starts.
#[derive(Default)]
pub struct FakeWeb {
    answers: Mutex<Vec<Answer>>,
    pages: Mutex<BTreeMap<String, (StatusCode, Bytes)>>,
}

struct Answer {
    name: String,
    record_type: &'static str,
    data: String,
}

impl FakeWeb {
    /// Answer a TXT query for `name` with `value`.
    pub fn txt(&self, name: &str, value: &str) {
        self.add(name, "TXT", value);
    }

    /// Answer a CNAME query for `name` with `target`.
    pub fn cname(&self, name: &str, target: &str) {
        self.add(name, "CNAME", target);
    }

    /// Answer a request for `url`, ignoring its query, with `status` and a JSON `body`.
    pub fn page(&self, url: &str, status: StatusCode, body: &Value) {
        let mut key = Url::parse(url).expect("a page URL");
        key.set_query(None);
        self.pages
            .lock()
            .expect("pages")
            .insert(key.to_string(), (status, Bytes::from(body.to_string())));
    }

    fn add(&self, name: &str, record_type: &'static str, data: &str) {
        self.answers.lock().expect("answers").push(Answer {
            name: name.trim_end_matches('.').to_ascii_lowercase(),
            record_type,
            data: data.to_owned(),
        });
    }

    fn answer(&self, request: &Request) -> Option<Response> {
        if request.url.host_str() == Some(DNS_HOST) {
            return Some(self.resolve(request));
        }
        let mut key = request.url.clone();
        key.set_query(None);
        let pages = self.pages.lock().expect("pages");
        let (status, body) = pages.get(key.as_str())?;
        Some(response(*status, body.clone()))
    }

    fn resolve(&self, request: &Request) -> Response {
        let query = |key: &str| {
            request
                .url
                .query_pairs()
                .find(|(name, _)| name == key)
                .map(|(_, value)| value.into_owned())
                .unwrap_or_default()
        };
        let name = query("name").trim_end_matches('.').to_ascii_lowercase();
        let record_type = query("type");
        let answers: Vec<Value> = self
            .answers
            .lock()
            .expect("answers")
            .iter()
            .filter(|answer| answer.name == name && answer.record_type == record_type)
            .map(|answer| match answer.record_type {
                "TXT" => json!({ "name": format!("{name}."), "type": 16, "TTL": 300, "data": format!("\"{}\"", answer.data) }),
                _ => json!({ "name": format!("{name}."), "type": 5, "TTL": 300, "data": format!("{}.", answer.data.trim_end_matches('.')) }),
            })
            .collect();
        let body = if answers.is_empty() {
            json!({ "Status": 0 })
        } else {
            json!({ "Status": 0, "Answer": answers })
        };
        response(StatusCode::OK, Bytes::from(body.to_string()))
    }
}

fn response(status: StatusCode, body: Bytes) -> Response {
    Response {
        status,
        headers: HeaderMap::new(),
        body,
    }
}

/// The egress a test server uses: [`FakeWeb`] answers first, the rest goes to `inner`.
pub(crate) struct WebEgress {
    pub(crate) web: Arc<FakeWeb>,
    pub(crate) inner: Arc<dyn Egress>,
}

impl Egress for WebEgress {
    fn send(&self, policy: Policy, request: Request) -> SendFuture<'_> {
        Box::pin(async move {
            match self.web.answer(&request) {
                Some(response) => Ok(response),
                None => self.inner.send(policy, request).await,
            }
        })
    }

    fn connect(&self, policy: Policy, request: WebSocketRequest) -> ConnectFuture<'_> {
        self.inner.connect(policy, request)
    }
}
