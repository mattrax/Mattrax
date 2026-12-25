//! The world's only network for calls a handler waits on: the server's
//! [`Egress`] routes each request by host to an in-process fake (the IdPs,
//! Cloud Services, CI issuers). A host nobody registered fails the trial, and
//! each call's fate (answered or timed out) comes from the delivery being run.
//! WebSocket upgrades are routed by host too, tagged with the replica that
//! opened them so the world can name a replica's socket.
#![expect(
    clippy::disallowed_types,
    reason = "the locks guard plain data and are never held across an await"
)]

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use mttx_egress::{ConnectFuture, Egress, Policy, Request, SendFuture, WebSocketRequest};
use mttx_machine::sim::CallFate;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The fates of the awaited calls in the step being run.
#[derive(Debug, Default)]
struct Fates {
    calls: Vec<CallFate>,
    next: usize,
}

/// Routes outbound calls by host.
#[derive(Default)]
pub struct Net {
    hosts: Mutex<BTreeMap<String, Arc<dyn Egress>>>,
    fates: Mutex<Fates>,
    unknown: Mutex<Vec<String>>,
    timed_out: Mutex<Vec<String>>,
}

impl Net {
    /// Answers every request to `host` with `egress`.
    pub fn register(&self, host: &str, egress: Arc<dyn Egress>) {
        lock(&self.hosts).insert(host.to_owned(), egress);
    }

    /// Fixes the fates of the next awaited calls, in the order they're made.
    /// Calls past the end are answered.
    pub fn set_fates(&self, calls: Vec<CallFate>) {
        *lock(&self.fates) = Fates { calls, next: 0 };
    }

    /// Requests to hosts nobody registered, since the last call.
    pub fn take_unknown(&self) -> Vec<String> {
        std::mem::take(&mut *lock(&self.unknown))
    }

    /// Calls that timed out by their fate, since the last call.
    pub fn take_timed_out(&self) -> Vec<String> {
        std::mem::take(&mut *lock(&self.timed_out))
    }

    fn fate(&self) -> CallFate {
        let mut fates = lock(&self.fates);
        let fate = fates.calls.get(fates.next).copied().unwrap_or_default();
        fates.next += 1;
        fate
    }
}

impl Egress for Net {
    fn send(&self, policy: Policy, request: Request) -> SendFuture<'_> {
        let host = request.url.host_str().unwrap_or_default().to_owned();
        let label = format!("{} {host}{}", request.method, request.url.path());
        let handler = lock(&self.hosts).get(&host).cloned();
        Box::pin(async move {
            let Some(handler) = handler else {
                lock(&self.unknown).push(label.clone());
                return Err(mttx_egress::Error::new(format!(
                    "the simulation has no host {host}: {label}"
                )));
            };
            if self.fate() == CallFate::TimeOut {
                lock(&self.timed_out).push(label.clone());
                return Err(mttx_egress::Error::new(format!("{label} timed out")));
            }
            handler.send(policy, request).await
        })
    }

    fn connect(&self, policy: Policy, request: WebSocketRequest) -> ConnectFuture<'_> {
        let host = request.url.host_str().unwrap_or_default().to_owned();
        let handler = lock(&self.hosts).get(&host).cloned();
        Box::pin(async move {
            let Some(handler) = handler else {
                lock(&self.unknown).push(format!("WebSocket {}", request.url));
                return Err(mttx_egress::Error::new(format!(
                    "the simulation has no host {host}"
                )));
            };
            handler.connect(policy, request).await
        })
    }
}

/// The header that names the replica a WebSocket upgrade came from. Only the
/// world reads it; Cloud Services' rules never do.
pub(crate) const REPLICA_HEADER: &str = "x-sim-replica";

/// One replica's view of the network: requests go through the world's
/// [`Net`], and its WebSocket upgrades say which replica opened them.
pub(crate) struct ReplicaNet {
    pub net: Arc<Net>,
    pub replica: usize,
}

impl Egress for ReplicaNet {
    fn send(&self, policy: Policy, request: Request) -> SendFuture<'_> {
        self.net.send(policy, request)
    }

    fn connect(&self, policy: Policy, mut request: WebSocketRequest) -> ConnectFuture<'_> {
        request
            .headers
            .insert(REPLICA_HEADER, http::HeaderValue::from(self.replica));
        self.net.connect(policy, request)
    }
}
