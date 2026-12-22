//! The state `mttx init` keeps between runs.
//!
//! The tenant ID is chosen and recorded in `<config>.pending` before the server
//! is asked to create it. A run that stops part way resumes from this file, so a
//! retry can't create a second tenant. Only `mttx init --abandon` removes it.

use std::path::{Path, PathBuf};

use mttx_domain::{TenantId, Timestamp};
use serde::{Deserialize, Serialize};

use crate::context::Context;
use crate::error::Error;
use crate::files::Mode;

/// A tenant `mttx init` has started creating.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingInit {
    /// The normalised server URL the tenant is created on.
    pub server: String,
    pub name: String,
    pub tenant_id: TenantId,
    /// The identity that asked for the tenant. Its approval, when Cloud
    /// Services is on, must come from this identity.
    pub requester_provider: String,
    pub requester_subject: String,
    /// Where the requester approves the link, once the server has said so.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approve_url: Option<String>,
    /// When that approval stops working.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<Timestamp>,
}

/// The pending file beside the configuration: `mattrax.yaml` gives
/// `mattrax.yaml.pending`.
pub fn pending_path(config: &Path) -> PathBuf {
    let mut name = config
        .file_name()
        .map(ToOwned::to_owned)
        .unwrap_or_default();
    name.push(".pending");
    config.with_file_name(name)
}

pub fn read_pending(context: &Context, path: &Path) -> Result<Option<PendingInit>, Error> {
    match context.files.read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes).map(Some).map_err(|error| {
            Error::Other(format!(
                "could not read '{}': {error}; delete it and run `mttx init` again, or use --abandon",
                path.display()
            ))
        }),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(Error::Other(format!(
            "could not read '{}': {error}",
            path.display()
        ))),
    }
}

pub fn write_pending(context: &Context, path: &Path, pending: &PendingInit) -> Result<(), Error> {
    let bytes = serde_json::to_vec_pretty(pending)?;
    context
        .files
        .write(path, &bytes, Mode::Private)
        .map_err(|error| Error::Other(format!("could not write '{}': {error}", path.display())))
}

pub fn remove_pending(context: &Context, path: &Path) -> Result<(), Error> {
    context
        .files
        .remove(path)
        .map_err(|error| Error::Other(format!("could not remove '{}': {error}", path.display())))
}

/// Adds the client-side `tenant.id` and `tenant.server` to a configuration the
/// server exported. The export's `tenant:` block comes first, so they go
/// straight after it. `server` is omitted for Mattrax Cloud.
pub fn render_config(
    exported: &str,
    tenant_id: &TenantId,
    server: Option<&str>,
) -> Result<String, Error> {
    let mut lines = exported.lines();
    let mut out = String::with_capacity(exported.len() + 128);
    let mut found = false;
    for line in lines.by_ref() {
        out.push_str(line);
        out.push('\n');
        if line == "tenant:" {
            found = true;
            break;
        }
    }
    if !found {
        return Err(Error::Other(
            "the server's configuration has no tenant block".to_owned(),
        ));
    }
    let rest: Vec<&str> = lines.collect();
    if rest
        .iter()
        .any(|line| line.starts_with("  id:") || line.starts_with("  server:"))
    {
        return Err(Error::Other(
            "the server's configuration already sets tenant.id or tenant.server".to_owned(),
        ));
    }
    out.push_str(&format!("  id: {tenant_id}\n"));
    if let Some(server) = server {
        out.push_str(&format!("  server: {}\n", serde_json::to_string(server)?));
    }
    for line in rest {
        out.push_str(line);
        out.push('\n');
    }
    Ok(out)
}
