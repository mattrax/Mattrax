use std::time::{SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use pkcs1::der::Decode as _;
use serde_json::json;

use crate::fake_http::{FakeHttp, FakeResponse};
use crate::server::PUBLIC_URL;

const SIGNING_KEY_PEM: &str = "-----BEGIN PRIVATE KEY-----
MIIEvQIBADANBgkqhkiG9w0BAQEFAASCBKcwggSjAgEAAoIBAQDKeIPCo0R1Vjqb
Mf8Nd8Wmje6oWMYSeBzcx6RzLNWNd5oR9sIQKMG1GK1r9Tsiy9mDHePJBjZGH0o/
ZPspaxW3Fxw9tNyOv98ilrpld0s0Yo/aJ3hfWjKRMsAUkskRudA5sZDpsmqyef1D
g2W26yLCqGmmkPDVZ0q9usJAQACOl69o+n68RvJSK2426jJWJGfHnd1AwqxUZiB/
z2QT07BRxG9NQ5rdKEWe9Wg7RC83LXOt02gXxzBAL1CtKuvFKGTL5bJjW5XD0UjS
UU38Kd/bzFM+TgZ3uOII+dsT4fo9qDg+PMArU5jm6M31pIYieIUynY0sjkbMITbL
cc/uG0P7AgMBAAECggEAINz0G0t/eRbIkcLJBdlC7jMWDE0cbohVvErLQ8aAgw2+
ptvJHpuplUiuyARt13VZlhFBP7JlF3dMsy14zCg4G20CMHctYB4p4ZCwKyKfGkma
f8DtpiHFw2YxYdAmwrHI578NKQwZ4A4yMBshD1JAZMgLyKAN9xVk6Za+oMnCords
ugfsbge0P5Y4TFG01tILQYkc7k9bzZ5Ps0IaC8g0PocieC9OQ3DyqXbKm4lelUVu
5KEuoUHdPvTibLsNc6lq9oYy7BFQvs+HFum2UMW3pHtz1A0boU7VEKL1WxiutH/9
zyNkkDhI0189pMdtxK9Y2ZM6RibIoah0uX1w9T3ewQKBgQDyxwojXjJeMIa32qEq
qeDSjzRqkNTa3kBYL+LM/C08yeLDFuIg7nYKFeBQRRWpTS2NkN/QQAyoagcG/w1H
8q+Z5nWq2AasskTKQH046QN/dHHjhG7+Jk+fq/No0OOm6Anoknin+uc0+UlWjSJN
Whkt8h51FfEQ6akHqO/4MKkoNwKBgQDVf34Yew2HUC0XE9iQnON18cbcl6GXAVwT
fUDrNuoHS6q2sIey2uJ5iT1tQqYIauXOo5eMvuFktla35X8iuuHRggASJJyLPU+D
WzHpLraByWeVy27cEwlaw2LYOIQGpa2HlvGih+haqbj79tvAOXTmNwdP8+7vuqdk
jAaAM/GYXQKBgQCfOkn87l/shLkmxl6j460PjFrddcYVEmVzMVz4AoEM+IAgYdbH
sH58mOJ44waU9ohk69rO8+MZZgjb3tXwFUx0jMEp3utpwrX5TJiUhccEhfPYO9is
GaZpW9aWLULSCifNgJtf2OBhTwp5mLEhuHEBQGYXdt+XrxhsbLGOvyOCuwKBgFfc
Aa5dZXHcAtJObn8EsW6mMuow1GTqQFQc5YxmquSZtQU9nHp0LWNKoSbHmMA6DZx+
Ii3fl630g7dmEG3gbnHjh9fvjSSX9JLgAqgtexnqImC4uUSD6QObCKBmkZ6Sq9jy
uznhqDM3SVMXgdOXUY4z8yRqBFhPffeY0EwOFExZAoGAakWGFjNBadYqLNwkwtzH
rgeZkH3NeBAc8bkWRZJKP50OL/yKgqWFP5XLoLHpkV04YC4EfAhIv6My3c3+8r8w
oYMSTTCkfFRWCAMjzgDO1uGva/n9Y4XYW099CgHMPbcrOw3f8zZFzAEZzhT8r6gc
zJ1Pr16JsgLiO4jrV5q6DY8=
-----END PRIVATE KEY-----
";

/// Stands in for GitHub Actions: serves the OIDC signing keys from a
/// [`FakeHttp`] and issues ID tokens for a workflow run. Point a server at it
/// with [`crate::TestServerBuilder::github`].
pub struct GithubActions {
    jwks: FakeHttp,
    key: apple_certs::PrivateKey,
}

/// The claims of one GitHub Actions job.
#[derive(Clone, Debug)]
pub struct GithubJob {
    pub repository: String,
    pub git_ref: String,
    pub environment: Option<String>,
}

impl GithubJob {
    pub fn new(repository: &str, git_ref: &str) -> Self {
        Self {
            repository: repository.to_owned(),
            git_ref: git_ref.to_owned(),
            environment: None,
        }
    }

    pub fn environment(mut self, environment: &str) -> Self {
        self.environment = Some(environment.to_owned());
        self
    }
}

impl GithubActions {
    pub async fn start() -> Self {
        let key = apple_certs::PrivateKey::from_pem(SIGNING_KEY_PEM).expect("signing key");
        let spki_der = key.public_key_spki_der().expect("public key");
        let spki = spki::SubjectPublicKeyInfoRef::from_der(&spki_der).expect("parse SPKI");
        let rsa = pkcs1::RsaPublicKeyRef::from_der(spki.subject_public_key.raw_bytes())
            .expect("parse RSA public key");
        let jwks = FakeHttp::start().await;
        jwks.set_fallback(FakeResponse::json(
            http::StatusCode::OK,
            &json!({ "keys": [{
                "kty": "RSA",
                "use": "sig",
                "alg": "RS256",
                "kid": "github-test",
                "n": URL_SAFE_NO_PAD.encode(rsa.modulus.as_bytes()),
                "e": URL_SAFE_NO_PAD.encode(rsa.public_exponent.as_bytes()),
            }] }),
        ));
        Self { jwks, key }
    }

    pub fn jwks_url(&self) -> String {
        format!("{}/.well-known/jwks", self.jwks.url())
    }

    /// A signed OIDC token for `job`, as `mttx` requests it inside a workflow.
    pub fn token(&self, job: &GithubJob) -> String {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system time")
            .as_secs();
        let header = json!({ "alg": "RS256", "typ": "JWT", "kid": "github-test" });
        let claims = json!({
            "iss": "https://token.actions.githubusercontent.com",
            "aud": PUBLIC_URL,
            "iat": now,
            "exp": now + 300,
            "repository": job.repository,
            "ref": job.git_ref,
            "environment": job.environment,
            "workflow": "Mattrax",
            "run_id": "1",
            "sha": "0000000000000000000000000000000000000000",
        });
        let signing_input = format!(
            "{}.{}",
            URL_SAFE_NO_PAD.encode(header.to_string()),
            URL_SAFE_NO_PAD.encode(claims.to_string())
        );
        let signature = self
            .key
            .sign_pkcs1v15_sha256(signing_input.as_bytes())
            .expect("sign token");
        format!("{signing_input}.{}", URL_SAFE_NO_PAD.encode(signature))
    }
}
