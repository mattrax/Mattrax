//! GitHub Actions OIDC token verification and CI rule matching.

use std::collections::HashMap;
use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use jsonwebtoken::jwk::JwkSet;
use jsonwebtoken::{Algorithm, DecodingKey, Validation, decode, decode_header};
use mttx_config_schema::ResolvedConfig;
use mttx_domain::{Actor, Clock, Email, SystemClock, Timestamp};
use serde::Deserialize;
use tokio::sync::RwLock;

const JWKS_URL: &str = "https://token.actions.githubusercontent.com/.well-known/jwks";
const ISSUER: &str = "https://token.actions.githubusercontent.com";
const CACHE_TTL: Duration = Duration::from_secs(600);

/// Why a GitHub OIDC token was rejected.
#[derive(Debug)]
pub enum OidcError {
    Malformed(String),
    Invalid(String),
    Unavailable(String),
}

impl fmt::Display for OidcError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Malformed(reason) => write!(f, "malformed GitHub OIDC token: {reason}"),
            Self::Invalid(reason) => write!(f, "invalid GitHub OIDC token: {reason}"),
            Self::Unavailable(reason) => write!(f, "could not verify GitHub OIDC token: {reason}"),
        }
    }
}

impl std::error::Error for OidcError {}

#[derive(Debug, Clone, Deserialize)]
struct Claims {
    #[serde(default)]
    repository: Option<String>,
    #[serde(rename = "ref", default)]
    git_ref: Option<String>,
    #[serde(default)]
    environment: Option<String>,
    #[serde(default)]
    workflow: Option<String>,
    #[serde(default)]
    run_id: Option<serde_json::Value>,
    #[serde(default)]
    sha: Option<String>,
}

/// Identifies a person or CI context.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VerifiedIdentity {
    Account(Email),
    Github(Actor),
}

impl VerifiedIdentity {
    pub fn actor(&self) -> Actor {
        match self {
            Self::Account(email) => Actor::Account {
                email: email.clone(),
            },
            Self::Github(actor) => actor.clone(),
        }
    }
}

/// Verifies GitHub Actions OIDC tokens against GitHub's cached JWKS.
pub struct OidcVerifier {
    client: reqwest::Client,
    keys: RwLock<Option<(Timestamp, HashMap<String, DecodingKey>)>>,
    clock: Arc<dyn Clock>,
}

impl Default for OidcVerifier {
    fn default() -> Self {
        Self::new(Arc::new(SystemClock))
    }
}

impl OidcVerifier {
    pub fn new(clock: Arc<dyn Clock>) -> Self {
        Self {
            client: reqwest::Client::builder()
                .timeout(Duration::from_secs(10))
                .build()
                .unwrap_or_else(|_| reqwest::Client::new()),
            keys: RwLock::new(None),
            clock,
        }
    }

    async fn keys(&self) -> Result<HashMap<String, DecodingKey>, OidcError> {
        {
            let cache = self.keys.read().await;
            if let Some((expires_at, keys)) = cache.as_ref()
                && *expires_at > self.clock.now()
            {
                return Ok(keys.clone());
            }
        }

        let response = self
            .client
            .get(JWKS_URL)
            .send()
            .await
            .map_err(|error| OidcError::Unavailable(error.to_string()))?;
        if !response.status().is_success() {
            return Err(OidcError::Unavailable(format!(
                "GitHub JWKS returned {}",
                response.status()
            )));
        }
        let body = response
            .text()
            .await
            .map_err(|error| OidcError::Unavailable(error.to_string()))?;
        let jwks: JwkSet = serde_json::from_str(&body)
            .map_err(|error| OidcError::Unavailable(format!("invalid JWKS: {error}")))?;

        let mut keys = HashMap::new();
        for jwk in jwks.keys {
            if let Some(kid) = jwk.common.key_id.clone()
                && let Ok(key) = DecodingKey::from_jwk(&jwk)
            {
                keys.insert(kid, key);
            }
        }

        let mut cache = self.keys.write().await;
        let expires_at = self
            .clock
            .now()
            .add_seconds(i64::try_from(CACHE_TTL.as_secs()).unwrap_or(600));
        *cache = Some((expires_at, keys.clone()));
        Ok(keys)
    }

    /// Verify a GitHub Actions OIDC JWT for the given server audience.
    pub async fn verify(&self, token: &str, audience: &str) -> Result<Actor, OidcError> {
        let header =
            decode_header(token).map_err(|error| OidcError::Malformed(error.to_string()))?;
        if header.alg != Algorithm::RS256 {
            return Err(OidcError::Invalid("expected RS256".to_owned()));
        }
        let kid = header
            .kid
            .ok_or_else(|| OidcError::Malformed("missing kid".to_owned()))?;
        let keys = self.keys().await?;
        let key = keys
            .get(&kid)
            .ok_or_else(|| OidcError::Invalid("unknown signing key".to_owned()))?;

        let mut validation = Validation::new(Algorithm::RS256);
        validation.set_audience(&[audience]);
        validation.set_issuer(&[ISSUER]);
        validation.set_required_spec_claims(&["exp", "iss", "aud"]);

        let data = decode::<Claims>(token, key, &validation)
            .map_err(|error| OidcError::Invalid(error.to_string()))?;
        let claims = data.claims;
        let repository = claims
            .repository
            .ok_or_else(|| OidcError::Invalid("missing repository claim".to_owned()))?;
        let git_ref = claims
            .git_ref
            .ok_or_else(|| OidcError::Invalid("missing ref claim".to_owned()))?;

        Ok(Actor::Github {
            repository,
            git_ref,
            environment: claims.environment,
            workflow: claims.workflow,
            run_id: claims.run_id.map(|value| match value {
                serde_json::Value::String(text) => text,
                other => other.to_string(),
            }),
            sha: claims.sha,
        })
    }
}

/// Whether a GitHub actor matches one of the tenant's CI rules.
pub fn github_allowed(actor: &Actor, config: &ResolvedConfig) -> bool {
    let Actor::Github {
        repository,
        git_ref,
        environment,
        ..
    } = actor
    else {
        return false;
    };
    let Some(ci) = &config.tenant.ci else {
        return false;
    };
    ci.github.iter().any(|rule| {
        rule.repository.eq_ignore_ascii_case(repository)
            && rule.git_ref.as_deref().is_none_or(|r| r == git_ref)
            && rule
                .environment
                .as_deref()
                .is_none_or(|e| environment.as_deref().is_some_and(|actual| actual == e))
    })
}

#[cfg(test)]
mod tests {
    use super::github_allowed;
    use mttx_config_schema::{Ci, GithubRule, ResolvedConfig, TenantConfig};
    use mttx_domain::{Actor, Email};

    fn config(rules: Vec<GithubRule>) -> ResolvedConfig {
        ResolvedConfig {
            tenant: TenantConfig {
                id: None,
                server: None,
                name: "Acme".to_owned(),
                icon: None,
                domain: None,
                support: None,
                ci: Some(Ci { github: rules }),
                sso: None,
                apple: None,
            },
            accounts: Vec::new(),
            policies: Vec::new(),
        }
    }

    fn workflow(repository: &str, git_ref: &str, environment: Option<&str>) -> Actor {
        Actor::Github {
            repository: repository.to_owned(),
            git_ref: git_ref.to_owned(),
            environment: environment.map(str::to_owned),
            workflow: None,
            run_id: None,
            sha: None,
        }
    }

    #[test]
    fn github_ci_rules_match_repository_ref_and_environment() {
        let config = config(vec![
            GithubRule {
                repository: "Acme/Infra".to_owned(),
                git_ref: Some("refs/heads/main".to_owned()),
                environment: None,
            },
            GithubRule {
                repository: "acme/infra".to_owned(),
                git_ref: None,
                environment: Some("production".to_owned()),
            },
        ]);
        assert!(github_allowed(
            &workflow("acme/infra", "refs/heads/main", None),
            &config
        ));
        assert!(github_allowed(
            &workflow("ACME/INFRA", "refs/heads/feature", Some("production")),
            &config
        ));
        assert!(!github_allowed(
            &workflow("acme/infra", "refs/heads/feature", None),
            &config
        ));
        assert!(!github_allowed(
            &workflow("acme/other", "refs/heads/main", Some("production")),
            &config
        ));
        assert!(!github_allowed(
            &Actor::Account {
                email: Email::parse("alice@example.com").expect("test email")
            },
            &config
        ));

        let without_ci = ResolvedConfig {
            tenant: TenantConfig {
                ci: None,
                ..config.tenant
            },
            ..config
        };
        assert!(!github_allowed(
            &workflow("acme/infra", "refs/heads/main", None),
            &without_ci
        ));
    }

    #[test]
    fn github_role_cannot_approve_promote_or_change_tenants() {
        use crate::auth::github_role_allows;
        use mttx_api::access::Scope;
        use mttx_api::{
            DeploymentsApprove, DeploymentsPromote, DeploymentsRead, TenantsRead, TenantsWrite,
        };

        assert!(!github_role_allows(DeploymentsApprove::NAME));
        assert!(!github_role_allows(DeploymentsPromote::NAME));
        assert!(!github_role_allows(TenantsWrite::NAME));
        assert!(github_role_allows(DeploymentsRead::NAME));
        assert!(github_role_allows(TenantsRead::NAME));
    }
}
