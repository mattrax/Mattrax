//! Who a sign-in names and where a session's sign-in came from: pure data and rules shared by access, sessions and sso.

use mttx_domain::Actor;
use std::fmt;
use std::str::FromStr;

use mttx_api::access::Identity;
use mttx_config_schema::MATTRAX_PROVIDER;
use mttx_domain::{Email, TenantId};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Where a session's sign-in came from: `mattrax`, or `<tenant>/<provider>`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub enum Origin {
    Mattrax,
    Tenant(TenantId, String),
}

impl Origin {
    /// The tenant whose provider this is. Mattrax SSO has none.
    pub fn tenant(&self) -> Option<&TenantId> {
        match self {
            Self::Mattrax => None,
            Self::Tenant(tenant, _) => Some(tenant),
        }
    }

    /// The provider's `id`: `mattrax`, or the tenant provider's ID.
    pub fn provider_id(&self) -> &str {
        match self {
            Self::Mattrax => MATTRAX_PROVIDER,
            Self::Tenant(_, provider) => provider,
        }
    }
}

impl fmt::Display for Origin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Mattrax => f.write_str(MATTRAX_PROVIDER),
            Self::Tenant(tenant, provider) => write!(f, "{tenant}/{provider}"),
        }
    }
}

impl FromStr for Origin {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, String> {
        if value == MATTRAX_PROVIDER {
            return Ok(Self::Mattrax);
        }
        let (tenant, provider) = value
            .split_once('/')
            .ok_or_else(|| format!("'{value}' names no tenant provider"))?;
        let parsed = TenantId::parse(tenant).map_err(|error| error.to_string())?;
        if parsed.as_str() != tenant {
            return Err(format!("'{tenant}' is not a canonical tenant ID"));
        }
        Ok(Self::Tenant(parsed, provider.to_owned()))
    }
}

impl TryFrom<String> for Origin {
    type Error = String;

    fn try_from(value: String) -> Result<Self, String> {
        value.parse()
    }
}

impl From<Origin> for String {
    fn from(origin: Origin) -> Self {
        origin.to_string()
    }
}

pub const SECRET_PURPOSE: &str = "idp-refresh-token";

/// A finished sign-in, as an handoff or a session records it. `idp_refresh_token`
/// is sealed under `SECRET_PURPOSE`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignIn {
    #[serde(flatten)]
    pub identity: Identity,
    pub origin: Origin,
    pub idp_refresh_token: Option<String>,
}

/// The identity from verified claims. Email counts only when the provider
/// marks it verified, and the subject is `sub`.
pub fn identity_from_claims(provider: &str, subject: &str, claims: &Value) -> Identity {
    let email = (claims.get("email_verified").and_then(Value::as_bool) == Some(true))
        .then(|| claims.get("email").and_then(Value::as_str))
        .flatten()
        .and_then(|email| Email::parse(email).ok());
    let claims_map = claims
        .as_object()
        .map(|object| {
            object
                .iter()
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect()
        })
        .unwrap_or_default();
    Identity {
        actor: Actor {
            provider: provider.to_owned(),
            subject: subject.to_owned(),
            email,
        },
        claims: claims_map,
    }
}
