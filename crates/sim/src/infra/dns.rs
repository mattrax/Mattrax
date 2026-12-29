//! The DNS resolver the server verifies domains with.
#![expect(
    clippy::disallowed_types,
    reason = "the locks guard plain data and are never held across an await"
)]

use std::sync::{Mutex, PoisonError};

use bytes::Bytes;
use http::{HeaderMap, HeaderValue, StatusCode};
use mttx_egress::{Egress, Policy, Request, Response, SendFuture};
use serde_json::{Value, json};

use crate::base::config::DOMAIN;

/// A DNS-over-HTTPS resolver. Each tenant that claims the domain publishes a
/// TXT record naming itself at `_mattrax.example.test`.
#[derive(Default)]
pub(crate) struct Dns {
    records: Mutex<Vec<String>>,
}

impl Dns {
    pub(crate) fn publish(&self, tenant: &str) {
        let mut records = self.records.lock().unwrap_or_else(PoisonError::into_inner);
        if !records.iter().any(|record| record == tenant) {
            records.push(tenant.to_owned());
        }
    }
}

impl Egress for Dns {
    fn send(&self, _policy: Policy, request: Request) -> SendFuture<'_> {
        let name = request
            .url
            .query_pairs()
            .find_map(|(key, value)| (key == "name").then(|| value.into_owned()))
            .unwrap_or_default();
        let answers: Vec<Value> = if name.trim_end_matches('.') == format!("_mattrax.{DOMAIN}") {
            self.records
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .iter()
                .map(|record| json!({ "name": format!("{name}."), "type": 16, "data": format!("\"{record}\"") }))
                .collect()
        } else {
            Vec::new()
        };
        Box::pin(async move {
            let mut headers = HeaderMap::new();
            headers.insert(
                http::header::CONTENT_TYPE,
                HeaderValue::from_static("application/dns-json"),
            );
            Ok(Response {
                status: StatusCode::OK,
                headers,
                body: Bytes::from(json!({ "Answer": answers }).to_string()),
            })
        })
    }
}
