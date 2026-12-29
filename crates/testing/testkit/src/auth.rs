use mttx_domain::Email;
use ruse::test::TestRequest;

use crate::server::TestServer;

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
