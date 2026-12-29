//! The request path: what a client or a browser sends a replica, and how the
//! response is judged before the world may use it.

use http::Method;
use mttx_testkit::TestRequest;
use serde_json::Value;

use crate::base::config::PUBLIC_URL;
use crate::base::failure::{Auth, Failure, Reply};
use crate::env::Env;
use crate::fakes::services::ServicesFake;
use crate::race::Prepared;
use crate::world::SESSION_COOKIE;

impl Env {
    /// Sends one request to `replica`. Fails the trial on a 5xx or on any
    /// response that contains a session secret.
    /// Commits the draft a create request returned, as a client does once the draft's files are
    /// uploaded. A create that didn't return a draft is returned unchanged.
    pub(crate) async fn commit_created(
        &self,
        cloud: &ServicesFake,
        replica: usize,
        deployments: &str,
        auth: Auth<'_>,
        created: Reply,
    ) -> Result<Reply, Failure> {
        let Some(id) = created.body.get("id").and_then(Value::as_str) else {
            return Ok(created);
        };
        if !(200..300).contains(&created.status) {
            return Ok(created);
        }
        self.call(
            cloud,
            replica,
            Method::POST,
            &format!("{deployments}/{id}/commit"),
            auth,
            None,
        )
        .await
    }

    pub(crate) async fn call(
        &self,
        cloud: &ServicesFake,
        replica: usize,
        method: Method,
        path: &str,
        auth: Auth<'_>,
        body: Option<Value>,
    ) -> Result<Reply, Failure> {
        let replica = self.replica_slot(replica);
        let url = format!("{PUBLIC_URL}{path}");
        let mut request: TestRequest<'_> =
            TestRequest::new(&*self.replica(replica).router, method.clone(), path);
        let label = format!("{method} {path} on replica {replica}");
        match auth {
            Auth::Bearer(credential) => {
                let proof = credential.key.proof_at(
                    method.as_str(),
                    &url,
                    Some(&credential.secret),
                    self.iat(),
                    &self.jti(),
                );
                request = request
                    .header("authorization", format!("DPoP {}", credential.secret))
                    .header("dpop", proof);
            }
            Auth::Cookie(credential, origin) => {
                request = request
                    .header("cookie", format!("{SESSION_COOKIE}={}", credential.secret))
                    .header("origin", origin);
            }
        }
        if let Some(body) = body {
            request = request.json(body);
        }
        self.finish(cloud, path, &label, request).await
    }

    /// Sends a browser's request to `replica`, with the headers it carries.
    pub(crate) async fn browser(
        &self,
        cloud: &ServicesFake,
        replica: usize,
        method: Method,
        path: &str,
        headers: &[(&'static str, String)],
        body: Option<Value>,
    ) -> Result<Reply, Failure> {
        let replica = self.replica_slot(replica);
        let label = format!("{method} {path} on replica {replica}");
        let mut request: TestRequest<'_> =
            TestRequest::new(&*self.replica(replica).router, method, path);
        for (name, value) in headers {
            request = request.header(name, value.clone());
        }
        if let Some(body) = body {
            request = request.json(body);
        }
        self.finish(cloud, path, &label, request).await
    }

    /// Sends `request` and judges the response: no 5xx without an injected
    /// outage, and no secret the world issued echoed back.
    /// Sends a request for \`path\` and judges the reply. Every refusal of a tenant route is noted,
    /// whichever transport sent it, so the audit check can match each denial the server logged.
    pub(crate) async fn finish(
        &self,
        cloud: &ServicesFake,
        path: &str,
        label: &str,
        request: TestRequest<'_>,
    ) -> Result<Reply, Failure> {
        let response = request.send().await;
        let text = response.text();
        let reply = self.judge(
            cloud,
            label,
            response.status.as_u16(),
            response.headers,
            &text,
        )?;
        self.record_response(path, reply.status, reply.code());
        Ok(reply)
    }

    /// Judges a response: no 5xx without an injected outage, and no secret the
    /// world issued echoed back.
    pub(crate) fn judge(
        &self,
        cloud: &ServicesFake,
        label: &str,
        status: u16,
        headers: http::HeaderMap,
        text: &str,
    ) -> Result<Reply, Failure> {
        let reply = Reply {
            status,
            headers,
            body: serde_json::from_str(text).unwrap_or(Value::Null),
        };
        let outage = (status == 502 || status == 503)
            && (self.outage()
                || (self.idp_down_anywhere() && reply.code() == Some("idp-unavailable")));
        let ungreeted = self.replicas().any(|replica| {
            replica.state.services_enabled()
                && replica.state.cloud.services.client_secret().is_none()
        });
        let outage = outage
            || ((cloud.unverifiable() || ungreeted)
                && status == 503
                && text.contains("\"services-unavailable\""))
            || (status == 503 && reply.code() == Some("session-refreshing"));
        if status >= 500 && !outage {
            return Err(Failure::new(
                "no-5xx",
                format!("{label} returned {status}: {text}"),
            ));
        }
        for secret in self.secrets() {
            if text.contains(secret.as_str()) {
                return Err(Failure::new(
                    "no-secret-echo",
                    format!("{label} echoed a secret"),
                ));
            }
        }
        Ok(reply)
    }

    /// Runs background work and the replicas' connections until neither
    /// moves: every frame each side sent has been handled.
    pub(crate) async fn settle_connections(&self, cloud: &ServicesFake) {
        let mut still = 0;
        let mut last = None;
        while still < 4 {
            self.background().settle().await;
            tokio::task::yield_now().await;
            let now = cloud.cloud().settle_mark();
            if last == Some(now) {
                still += 1;
            } else {
                still = 0;
                last = Some(now);
            }
        }
    }
}

impl Env {
    /// Sends one prepared request to its replica.
    pub(crate) async fn send(
        &self,
        cloud: &ServicesFake,
        request: &Prepared,
    ) -> Result<Reply, Failure> {
        self.call(
            &cloud,
            request.replica,
            request.method.clone(),
            &request.path,
            Auth::Bearer(&request.credential),
            request.body.clone(),
        )
        .await
    }
}
