use std::sync::{Arc, RwLock};
use std::time::Duration;

use jiff::Timestamp;
use url::Url;

use crate::{CredentialsError, env_value};

/// The default EC2 instance metadata endpoint.
const METADATA_ENDPOINT: &str = "http://169.254.169.254";

/// How long an IMDSv2 session token is requested to stay valid.
const METADATA_TOKEN_TTL_SECONDS: &str = "21600";

/// How long before expiration role credentials are refreshed.
const REFRESH_MARGIN: Duration = Duration::from_secs(5 * 60);

/// An AWS access key, with a session token for temporary credentials.
#[derive(Clone)]
pub struct Credentials {
    pub access_key_id: String,
    pub secret_access_key: String,
    pub session_token: Option<String>,
}

impl std::fmt::Debug for Credentials {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Credentials")
            .field("access_key_id", &self.access_key_id)
            .finish_non_exhaustive()
    }
}

/// Finds AWS credentials and keeps temporary ones fresh.
///
/// AWS_ACCESS_KEY_ID, AWS_SECRET_ACCESS_KEY and optionally AWS_SESSION_TOKEN
/// win when set. Otherwise temporary credentials for the EC2 instance's IAM
/// role are loaded over IMDSv2 and refreshed before they expire. Clones share
/// the cache.
#[derive(Clone, Debug)]
pub struct CredentialsProvider {
    source: Source,
    cached: Arc<RwLock<Option<Cached>>>,
}

#[derive(Clone, Debug)]
enum Source {
    Static(Credentials),
    Metadata { endpoint: String },
}

#[derive(Clone, Debug)]
struct Cached {
    credentials: Credentials,
    expires_at: Timestamp,
}

impl CredentialsProvider {
    pub fn from_env() -> Result<Self, CredentialsError> {
        let key = env_value("AWS_ACCESS_KEY_ID");
        let secret = env_value("AWS_SECRET_ACCESS_KEY");
        let source = match (key, secret) {
            (Some(access_key_id), Some(secret_access_key)) => Source::Static(Credentials {
                access_key_id,
                secret_access_key,
                session_token: env_value("AWS_SESSION_TOKEN"),
            }),
            (Some(_), None) | (None, Some(_)) => return Err(CredentialsError::Missing),
            (None, None) => {
                if env_value("AWS_EC2_METADATA_DISABLED")
                    .is_some_and(|value| value.eq_ignore_ascii_case("true"))
                {
                    return Err(CredentialsError::Missing);
                }
                let endpoint = env_value("AWS_EC2_METADATA_SERVICE_ENDPOINT")
                    .unwrap_or_else(|| METADATA_ENDPOINT.to_owned());
                let endpoint = endpoint.trim_end_matches('/').to_owned();
                if let Err(source) = Url::parse(&endpoint) {
                    return Err(CredentialsError::MetadataEndpoint {
                        value: endpoint,
                        source,
                    });
                }
                Source::Metadata { endpoint }
            }
        };
        Ok(Self {
            source,
            cached: Arc::new(RwLock::new(None)),
        })
    }

    /// Fixed credentials, for tests and embedding.
    pub fn fixed(credentials: Credentials) -> Self {
        Self {
            source: Source::Static(credentials),
            cached: Arc::new(RwLock::new(None)),
        }
    }

    /// Current credentials. Instance role credentials are fetched when missing
    /// or about to expire; if that fails, unexpired cached ones are used.
    pub async fn get(&self, http: &reqwest::Client) -> Result<Credentials, CredentialsError> {
        let endpoint = match &self.source {
            Source::Static(credentials) => return Ok(credentials.clone()),
            Source::Metadata { endpoint } => endpoint,
        };
        let now = Timestamp::now();
        if let Some(cached) = self.read_cached()
            && !needs_refresh(&cached, now)
        {
            return Ok(cached.credentials);
        }
        match fetch_metadata_credentials(http, endpoint).await {
            Ok(cached) => {
                let credentials = cached.credentials.clone();
                self.store_cached(cached);
                Ok(credentials)
            }
            Err(error) => match self.read_cached() {
                Some(cached) if cached.expires_at > Timestamp::now() => Ok(cached.credentials),
                _ => Err(error),
            },
        }
    }

    fn read_cached(&self) -> Option<Cached> {
        match self.cached.read() {
            Ok(cached) => cached.clone(),
            Err(poisoned) => poisoned.into_inner().clone(),
        }
    }

    fn store_cached(&self, cached: Cached) {
        match self.cached.write() {
            Ok(mut guard) => *guard = Some(cached),
            Err(poisoned) => *poisoned.into_inner() = Some(cached),
        }
    }
}

fn needs_refresh(cached: &Cached, now: Timestamp) -> bool {
    match now.checked_add(REFRESH_MARGIN) {
        Ok(threshold) => cached.expires_at <= threshold,
        Err(_) => false,
    }
}

async fn metadata_text(
    request: reqwest::RequestBuilder,
    operation: &'static str,
) -> Result<String, CredentialsError> {
    let response = request
        .send()
        .await
        .map_err(|source| CredentialsError::MetadataRequest { operation, source })?;
    if !response.status().is_success() {
        return Err(CredentialsError::MetadataStatus {
            operation,
            status: response.status(),
        });
    }
    response
        .text()
        .await
        .map_err(|source| CredentialsError::MetadataRequest { operation, source })
}

async fn fetch_metadata_credentials(
    http: &reqwest::Client,
    endpoint: &str,
) -> Result<Cached, CredentialsError> {
    let token = metadata_text(
        http.put(format!("{endpoint}/latest/api/token")).header(
            "x-aws-ec2-metadata-token-ttl-seconds",
            METADATA_TOKEN_TTL_SECONDS,
        ),
        "fetch EC2 metadata token",
    )
    .await?;
    let token = token.trim();
    if token.is_empty() {
        return Err(CredentialsError::MetadataFormat { field: "token" });
    }

    let roles = metadata_text(
        http.get(format!(
            "{endpoint}/latest/meta-data/iam/security-credentials/"
        ))
        .header("x-aws-ec2-metadata-token", token),
        "load EC2 instance role",
    )
    .await?;
    let role = roles
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .ok_or(CredentialsError::MetadataFormat { field: "role" })?;
    if !role.bytes().all(is_role_name_byte) {
        return Err(CredentialsError::MetadataFormat { field: "role" });
    }

    let body = metadata_text(
        http.get(format!(
            "{endpoint}/latest/meta-data/iam/security-credentials/{role}"
        ))
        .header("x-aws-ec2-metadata-token", token),
        "load EC2 instance credentials",
    )
    .await?;
    parse_metadata_credentials(&body)
}

fn is_role_name_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || b"+=,.@_-".contains(&byte)
}

fn parse_metadata_credentials(body: &str) -> Result<Cached, CredentialsError> {
    let response: serde_json::Value = serde_json::from_str(body)
        .map_err(|_| CredentialsError::MetadataFormat { field: "response" })?;
    if response.get("Code").and_then(serde_json::Value::as_str) != Some("Success") {
        return Err(CredentialsError::MetadataFormat { field: "Code" });
    }
    let field = |field: &'static str| {
        response
            .get(field)
            .and_then(serde_json::Value::as_str)
            .filter(|value| !value.is_empty())
            .ok_or(CredentialsError::MetadataFormat { field })
    };
    let expires_at = field("Expiration")?.parse::<Timestamp>().map_err(|_| {
        CredentialsError::MetadataFormat {
            field: "Expiration",
        }
    })?;
    Ok(Cached {
        credentials: Credentials {
            access_key_id: field("AccessKeyId")?.to_owned(),
            secret_access_key: field("SecretAccessKey")?.to_owned(),
            session_token: Some(field("Token")?.to_owned()),
        },
        expires_at,
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn parses_metadata_credentials() {
        let json = r#"{
            "Code": "Success",
            "AccessKeyId": "ASIAEXAMPLEKEY",
            "SecretAccessKey": "example-secret",
            "Token": "example-token",
            "Expiration": "2026-12-22T23:10:09Z"
        }"#;
        let parsed = parse_metadata_credentials(json).unwrap();
        assert_eq!(parsed.credentials.access_key_id, "ASIAEXAMPLEKEY");
        assert_eq!(parsed.credentials.secret_access_key, "example-secret");
        assert_eq!(
            parsed.credentials.session_token.as_deref(),
            Some("example-token")
        );
        assert_eq!(
            parsed.expires_at,
            "2026-12-22T23:10:09Z".parse::<Timestamp>().unwrap()
        );
    }
}
