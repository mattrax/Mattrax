//! Pure readings of the server's replies: the deployment IDs a request answered with, and the genesis a tenant created with.

use mttx_domain::DeploymentId;
use serde_json::Value;

use crate::base::failure::{Failure, Reply};

/// The version a deployment's reply names.
pub(crate) fn id_of(reply: &Reply) -> Result<DeploymentId, Failure> {
    reply
        .body
        .get("id")
        .and_then(Value::as_str)
        .and_then(|id| DeploymentId::parse(id).ok())
        .ok_or_else(|| Failure::new("deploy", format!("no deployment ID in {}", reply.body)))
}

pub(crate) fn genesis_of(reply: &Reply) -> Result<DeploymentId, Failure> {
    reply
        .body
        .get("active_deployment")
        .and_then(Value::as_str)
        .and_then(|id| DeploymentId::parse(id).ok())
        .ok_or_else(|| Failure::new("setup", format!("no genesis deployment in {}", reply.body)))
}
