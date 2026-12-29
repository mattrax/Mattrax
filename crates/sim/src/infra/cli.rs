//! What a CLI actor runs on: `mttx-client` itself, with an egress that hands
//! each request to a replica's router in process and an in-memory credentials
//! file. The CLI's own flows (device sign-in, the Mattrax account, polling,
//! choosing and exchanging credentials, sign-out) run unchanged.
#![expect(
    clippy::disallowed_types,
    reason = "the locks guard plain data and are never held across an await"
)]

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use crate::seams::util::lock;
use mttx_client::{Files, Mode};
use mttx_domain::{Clock, Timestamp};
use mttx_egress::{Egress, Policy, Request, Response, SendFuture};

/// The replicas' routers, replaced when a replica restarts.
#[derive(Default)]
pub(crate) struct Routers {
    routers: Mutex<Vec<Arc<ruse::Router>>>,
    /// Server errors the CLI saw, as `status METHOD path`.
    errors: Mutex<Vec<String>>,
    /// The routes the server refused with a 403, and the error code it gave.
    refusals: Mutex<Vec<(String, Option<String>)>>,
}

impl Routers {
    pub fn set(&self, index: usize, router: Arc<ruse::Router>) {
        let mut routers = lock(&self.routers);
        if index < routers.len() {
            routers[index] = router;
        } else {
            routers.push(router);
        }
    }

    fn get(&self, index: usize) -> Option<Arc<ruse::Router>> {
        let routers = lock(&self.routers);
        (!routers.is_empty()).then(|| Arc::clone(&routers[index % routers.len()]))
    }

    /// Records what the CLI saw of one response: a refusal for a 403, an error for a 5xx.
    pub fn observe(
        &self,
        status: http::StatusCode,
        method: &http::Method,
        path: &str,
        body: &[u8],
    ) {
        if status == http::StatusCode::FORBIDDEN {
            let code = serde_json::from_slice::<serde_json::Value>(body)
                .ok()
                .and_then(|value| {
                    value
                        .get("code")
                        .and_then(serde_json::Value::as_str)
                        .map(str::to_owned)
                });
            lock(&self.refusals).push((path.to_owned(), code));
        }
        if status.is_server_error() {
            lock(&self.errors).push(format!(
                "{status} {method} {path}: {}",
                String::from_utf8_lossy(body)
            ));
        }
    }

    /// Takes the server errors the CLI saw since the last call.
    pub fn take_errors(&self) -> Vec<String> {
        std::mem::take(&mut *lock(&self.errors))
    }

    /// Takes the refusals the CLI saw since the last call: each route and the error code.
    pub fn take_refusals(&self) -> Vec<(String, Option<String>)> {
        std::mem::take(&mut *lock(&self.refusals))
    }
}

/// The CLI's network: every request to the server's host goes to one
/// replica, and requests to Cloud Services' host go to its fake.
pub(crate) struct ReplicaEgress {
    pub routers: Arc<Routers>,
    pub replica: usize,
    pub host: &'static str,
    pub services: Option<(&'static str, Arc<dyn Egress>)>,
}

impl Egress for ReplicaEgress {
    fn send(&self, policy: Policy, request: Request) -> SendFuture<'_> {
        if let Some((host, services)) = &self.services
            && request.url.host_str() == Some(*host)
        {
            return services.send(policy, request);
        }
        Box::pin(async move {
            if request.url.host_str() != Some(self.host) {
                return Err(mttx_egress::Error::new(format!(
                    "the simulation has no network: {} {}",
                    request.method, request.url
                )));
            }
            let router = self
                .routers
                .get(self.replica)
                .ok_or_else(|| mttx_egress::Error::new("no replica is running"))?;
            let path = match request.url.query() {
                Some(query) => format!("{}?{query}", request.url.path()),
                None => request.url.path().to_owned(),
            };
            let method = request.method.clone();
            let mut http_request = http::Request::builder()
                .method(request.method)
                .uri(path.as_str())
                .body(ruse::Body::from(request.body))
                .map_err(|error| mttx_egress::Error::new(error.to_string()))?;
            *http_request.headers_mut() = request.headers;
            let response = router.handle(http_request).await;
            let (parts, body) = response.into_parts();
            let body = body
                .collect()
                .await
                .map_err(|error| mttx_egress::Error::new(error.to_string()))?;
            self.routers.observe(parts.status, &method, &path, &body);
            Ok(Response {
                status: parts.status,
                headers: parts.headers,
                body,
            })
        })
    }
}

/// An in-memory file system for one CLI's credentials.
pub(crate) struct MemFiles {
    clock: Arc<dyn Clock>,
    files: Mutex<BTreeMap<PathBuf, (Vec<u8>, Timestamp)>>,
}

impl MemFiles {
    pub fn new(clock: Arc<dyn Clock>) -> Self {
        Self {
            clock,
            files: Mutex::new(BTreeMap::new()),
        }
    }
}

impl Files for MemFiles {
    fn read(&self, path: &Path) -> io::Result<Vec<u8>> {
        lock(&self.files)
            .get(path)
            .map(|(bytes, _)| bytes.clone())
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, path.display().to_string()))
    }

    fn write(&self, path: &Path, bytes: &[u8], _mode: Mode) -> io::Result<()> {
        lock(&self.files).insert(path.to_path_buf(), (bytes.to_vec(), self.clock.now()));
        Ok(())
    }

    fn create_new(&self, path: &Path) -> io::Result<bool> {
        let mut files = lock(&self.files);
        if files.contains_key(path) {
            return Ok(false);
        }
        files.insert(path.to_path_buf(), (Vec::new(), self.clock.now()));
        Ok(true)
    }

    fn remove(&self, path: &Path) -> io::Result<()> {
        lock(&self.files).remove(path);
        Ok(())
    }

    fn is_file(&self, path: &Path) -> bool {
        lock(&self.files).contains_key(path)
    }

    fn canonicalize(&self, path: &Path) -> io::Result<PathBuf> {
        Ok(path.to_path_buf())
    }
}
