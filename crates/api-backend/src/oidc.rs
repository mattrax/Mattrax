//! GitHub Actions OIDC token verification and CI rule matching.

use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use http::Method;
use jsonwebtoken::jwk::JwkSet;
use jsonwebtoken::{Algorithm, DecodingKey, Validation, decode, decode_header};
use mttx_config_schema::{CI_DEFAULT_SCOPES, GithubRule, ResolvedConfig};
use mttx_domain::{Actor, Clock, Email, Timestamp};
use mttx_egress::{Egress, Policy, Request};
use serde::Deserialize;
use tokio::sync::RwLock;
use url::Url;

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
    egress: Arc<dyn Egress>,
    jwks_url: String,
    keys: RwLock<Option<(Timestamp, BTreeMap<String, DecodingKey>)>>,
    clock: Arc<dyn Clock>,
}

impl OidcVerifier {
    pub fn new(clock: Arc<dyn Clock>, egress: Arc<dyn Egress>) -> Self {
        Self::with_jwks_url(clock, egress, JWKS_URL)
    }

    /// Fetch signing keys from `jwks_url` instead of GitHub, for tests.
    pub fn with_jwks_url(
        clock: Arc<dyn Clock>,
        egress: Arc<dyn Egress>,
        jwks_url: impl Into<String>,
    ) -> Self {
        Self {
            egress,
            jwks_url: jwks_url.into(),
            keys: RwLock::new(None),
            clock,
        }
    }

    async fn keys(&self) -> Result<BTreeMap<String, DecodingKey>, OidcError> {
        {
            let cache = self.keys.read().await;
            if let Some((expires_at, keys)) = cache.as_ref()
                && *expires_at > self.clock.now()
            {
                return Ok(keys.clone());
            }
        }

        let url = Url::parse(&self.jwks_url)
            .map_err(|error| OidcError::Unavailable(error.to_string()))?;
        let response = self
            .egress
            .send(Policy::Trusted, Request::new(Method::GET, url))
            .await
            .map_err(|error| OidcError::Unavailable(error.to_string()))?;
        if !response.status.is_success() {
            return Err(OidcError::Unavailable(format!(
                "GitHub JWKS returned {}",
                response.status
            )));
        }
        let jwks: JwkSet = serde_json::from_slice(&response.body)
            .map_err(|error| OidcError::Unavailable(format!("invalid JWKS: {error}")))?;

        let mut keys = BTreeMap::new();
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

/// The tenant's CI rules that match a GitHub actor.
fn matching_rules<'a>(
    actor: &'a Actor,
    config: &'a ResolvedConfig,
) -> impl Iterator<Item = &'a GithubRule> {
    let (rules, claims) = match actor {
        Actor::Github {
            repository,
            git_ref,
            environment,
            ..
        } => (
            config
                .tenant
                .ci
                .as_ref()
                .map(|ci| ci.github.as_slice())
                .unwrap_or_default(),
            Some((repository, git_ref, environment.as_deref())),
        ),
        Actor::Account { .. } => (&[][..], None),
    };
    rules.iter().filter(move |rule| {
        claims.is_some_and(|(repository, git_ref, environment)| {
            rule.repository.eq_ignore_ascii_case(repository)
                && rule.git_ref.as_deref().is_none_or(|r| r == git_ref)
                && rule
                    .environment
                    .as_deref()
                    .is_none_or(|e| environment == Some(e))
        })
    })
}

/// Whether a GitHub actor matches one of the tenant's CI rules.
pub fn github_allowed(actor: &Actor, config: &ResolvedConfig) -> bool {
    matching_rules(actor, config).next().is_some()
}

/// Whether a rule matching a GitHub actor grants `scope`.
pub fn github_grants(actor: &Actor, config: &ResolvedConfig, scope: &str) -> bool {
    matching_rules(actor, config).any(|rule| rule.grants(scope))
}

/// Whether a GitHub actor could still create deployments under `config`.
pub fn github_can_create_deployments(actor: &Actor, config: &ResolvedConfig) -> bool {
    CI_DEFAULT_SCOPES
        .iter()
        .all(|scope| github_grants(actor, config, scope))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;
    use mttx_domain::{Identifier, SystemClock, SystemEntropy};

    fn tenant_id() -> mttx_domain::TenantId {
        mttx_domain::TenantId::generate(&SystemClock, &SystemEntropy)
    }

    fn config(ci: serde_json::Value) -> ResolvedConfig {
        serde_json::from_value(serde_json::json!({
            "tenant": { "id": tenant_id().as_str(), "name": "Acme", "ci": ci },
            "accounts": [{ "email": "a@example.test" }],
        }))
        .unwrap()
    }

    fn actor(repository: &str, git_ref: &str, environment: Option<&str>) -> Actor {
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
    fn repository_matches_case_insensitively() {
        let config = config(serde_json::json!({ "github": [{ "repository": "Acme/Fleet" }] }));
        assert!(github_allowed(
            &actor("acme/fleet", "refs/heads/x", None),
            &config
        ));
        assert!(!github_allowed(
            &actor("acme/fleet-fork", "refs/heads/x", None),
            &config
        ));
        assert!(!github_allowed(
            &actor("evil/fleet", "refs/heads/x", None),
            &config
        ));
    }

    #[test]
    fn ref_and_environment_must_match_when_the_rule_sets_them() {
        let config = config(serde_json::json!({ "github": [{
            "repository": "acme/fleet",
            "ref": "refs/heads/main",
            "environment": "production",
        }] }));
        assert!(github_allowed(
            &actor("acme/fleet", "refs/heads/main", Some("production")),
            &config
        ));
        for actor in [
            actor("acme/fleet", "refs/heads/main", None),
            actor("acme/fleet", "refs/heads/main", Some("Production")),
            actor("acme/fleet", "refs/heads/feature", Some("production")),
            actor("acme/fleet", "refs/heads/main-2", Some("production")),
        ] {
            assert!(!github_allowed(&actor, &config), "{actor:?}");
        }
    }

    #[test]
    fn nothing_is_allowed_without_ci_rules_or_for_accounts() {
        let config_without_ci: ResolvedConfig = serde_json::from_value(serde_json::json!({
            "tenant": { "id": tenant_id().as_str(), "name": "Acme" },
            "accounts": [],
        }))
        .unwrap();
        assert!(!github_allowed(
            &actor("acme/fleet", "refs/heads/main", None),
            &config_without_ci
        ));
        let config = config(serde_json::json!({ "github": [{ "repository": "acme/fleet" }] }));
        let account = Actor::Account {
            email: Email::parse("a@example.test").unwrap(),
        };
        assert!(!github_allowed(&account, &config));
    }

    #[test]
    fn rules_grant_only_the_create_deployment_scopes_unless_they_list_more() {
        let config = config(serde_json::json!({ "github": [
            { "repository": "acme/fleet", "ref": "refs/heads/main" },
            { "repository": "acme/fleet", "ref": "refs/heads/ops", "scopes": ["devices:read"] },
        ] }));
        let main = actor("acme/fleet", "refs/heads/main", None);
        assert!(github_grants(&main, &config, "deployments:write"));
        assert!(github_grants(&main, &config, "secrets:read"));
        for scope in [
            "deployments:read",
            "secrets:write",
            "devices:manage",
            "apns:write",
        ] {
            assert!(!github_grants(&main, &config, scope), "{scope}");
        }
        let ops = actor("acme/fleet", "refs/heads/ops", None);
        assert!(github_grants(&ops, &config, "devices:read"));
        assert!(!github_grants(&ops, &config, "deployments:write"));
    }

    #[test]
    fn approve_promote_and_tenant_writes_are_never_granted_even_if_listed() {
        let config = config(serde_json::json!({ "github": [{
            "repository": "acme/fleet",
            "scopes": ["deployments:approve", "deployments:promote", "tenants:write", "account:read"],
        }] }));
        let actor = actor("acme/fleet", "refs/heads/main", None);
        for scope in [
            "deployments:approve",
            "deployments:promote",
            "tenants:write",
            "account:read",
        ] {
            assert!(!github_grants(&actor, &config, scope), "{scope}");
        }
    }

    #[test]
    fn every_api_scope_is_either_grantable_to_ci_or_explicitly_withheld() {
        use mttx_api::access::{ALL_SCOPES, AccountRead, OfflineAccess, Scope};
        use mttx_config_schema::{CI_FORBIDDEN_SCOPES, CI_GRANTABLE_SCOPES};

        let account_only = [AccountRead::NAME, OfflineAccess::NAME];
        for scope in ALL_SCOPES {
            let grantable = CI_GRANTABLE_SCOPES.contains(&scope.name);
            let withheld =
                CI_FORBIDDEN_SCOPES.contains(&scope.name) || account_only.contains(&scope.name);
            assert!(
                grantable != withheld,
                "decide whether CI may hold {}",
                scope.name
            );
        }
        for scope in CI_GRANTABLE_SCOPES.iter().chain(CI_FORBIDDEN_SCOPES) {
            assert!(
                ALL_SCOPES.iter().any(|defined| defined.name == *scope),
                "{scope} is not an API scope"
            );
        }
    }

    #[tokio::test]
    async fn tokens_that_are_not_rs256_jwts_are_rejected_before_fetching_keys() {
        crate::install_tls_provider();
        let verifier = OidcVerifier::new(
            Arc::new(SystemClock),
            Arc::new(mttx_egress::ReqwestEgress::new().unwrap()),
        );
        assert!(matches!(
            verifier.verify("not-a-jwt", "http://mattrax.test").await,
            Err(OidcError::Malformed(_))
        ));
        // {"alg":"HS256","typ":"JWT"}
        let hs256 = "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.e30.c2ln";
        assert!(matches!(
            verifier.verify(hs256, "http://mattrax.test").await,
            Err(OidcError::Invalid(_))
        ));
        // {"alg":"RS256"} without a kid
        let no_kid = "eyJhbGciOiJSUzI1NiJ9.e30.c2ln";
        assert!(matches!(
            verifier.verify(no_kid, "http://mattrax.test").await,
            Err(OidcError::Malformed(_))
        ));
    }
}
