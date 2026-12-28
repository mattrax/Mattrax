use mttx_domain::{Email, Timestamp};
use ruse::test::TestRequest;

use crate::dpop::DpopKey;
use crate::server::TestServer;

/// A session secret and the DPoP key it is bound to. Every request needs a
/// proof for its exact method and URL.
#[derive(Clone, Debug)]
pub struct Credential {
    pub secret: String,
    pub key: DpopKey,
}

impl Credential {
    /// Sign `request` as this session for `method` on `url`, with a proof issued at `now`.
    pub fn apply<'a>(
        &self,
        request: TestRequest<'a>,
        method: &str,
        url: &str,
        now: Timestamp,
    ) -> TestRequest<'a> {
        let proof = self.key.proof(method, url, Some(&self.secret), now);
        request
            .header("authorization", format!("DPoP {}", self.secret))
            .header("dpop", &proof)
    }
}

/// A browser holding a session cookie.
pub struct Browser<'a> {
    server: &'a TestServer,
    cookie: String,
}

impl<'a> Browser<'a> {
    /// A browser signed in as `email` through the server's provider.
    pub async fn signed_in(server: &'a TestServer, email: &Email) -> Browser<'a> {
        let credential = server.session_for(email).await;
        Browser {
            server,
            cookie: format!("__Host-mattrax_session={}", credential.secret),
        }
    }

    pub fn cookie_header(&self) -> &str {
        &self.cookie
    }

    pub fn get(&self, path: impl Into<String>) -> TestRequest<'a> {
        self.server.get(path).header("cookie", &self.cookie)
    }

    pub fn post(&self, path: impl Into<String>) -> TestRequest<'a> {
        self.server.post(path).header("cookie", &self.cookie)
    }

    pub fn delete(&self, path: impl Into<String>) -> TestRequest<'a> {
        self.server.delete(path).header("cookie", &self.cookie)
    }
}
