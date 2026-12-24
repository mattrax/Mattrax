//! What the client needs from its host: time, randomness, outbound HTTP, files
//! and the few environment values it may use. The application builds one
//! `Context` at startup; the client never reads the process environment itself.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use mttx_domain::{Clock, Entropy};
use mttx_egress::Egress;

use crate::files::Files;

#[derive(Clone)]
pub struct Context {
    pub clock: Arc<dyn Clock>,
    pub entropy: Arc<dyn Entropy>,
    pub egress: Arc<dyn Egress>,
    pub files: Arc<dyn Files>,
    /// The credentials file.
    pub credentials_path: PathBuf,
    /// `MTTX_OIDC_TOKEN`: an OIDC token from any issuer, sent as a bearer token.
    /// It takes precedence over every other credential.
    pub oidc_token: Option<String>,
    /// GitHub Actions' OIDC request, when the job has one.
    pub github_oidc: Option<GithubOidc>,
    /// Mattrax Cloud Services, where the Mattrax account signs in. `None`
    /// when it is turned off.
    pub services_url: Option<String>,
}

impl Context {
    /// The directory `mttx` keeps credentials and creator keys in.
    pub fn config_dir(&self) -> PathBuf {
        self.credentials_path
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_default()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GithubOidc {
    /// `ACTIONS_ID_TOKEN_REQUEST_URL`.
    pub request_url: String,
    /// `ACTIONS_ID_TOKEN_REQUEST_TOKEN`, sent as the bearer token.
    pub request_token: String,
}

impl mttx_machine::Entropy for Context {
    fn fill_bytes(&self, dst: &mut [u8]) {
        self.entropy.fill_bytes(dst);
    }
}
