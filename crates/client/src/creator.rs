//! Creator keys: P-256 keys an operator lists in a server's
//! `MATTRAX_TENANT_CREATORS`, which sign the key grants `mttx init` creates
//! tenants with. Kept beside the credentials file, hardware-backed when the
//! machine can.

use std::io;
use std::path::PathBuf;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use mttx_domain::{TenantId, Timestamp};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest as _, Sha256};

use crate::client::normalise_server;
use crate::context::Context;
use crate::credentials::StoredKey;
use crate::dpop::{DpopKey, KeyStore, create_key};
use crate::error::Error;
use crate::files::Mode;

/// The JWT `typ` of a tenant creation grant.
pub const GRANT_TYPE: &str = "mattrax-tenant-grant+jwt";

/// How long a key grant `mttx` signs lives.
pub const GRANT_LIFETIME_SECONDS: i64 = 300;

/// One creator key.
#[derive(Clone, Serialize, Deserialize)]
pub struct StoredCreatorKey {
    pub name: String,
    /// Base64url (no padding) of SHA-256 over the public key.
    pub id: String,
    /// The 65-byte uncompressed SEC1 public key, base64url without padding.
    pub public_key: String,
    pub created_at: Timestamp,
    pub key: StoredKey,
}

impl StoredCreatorKey {
    /// The `MATTRAX_TENANT_CREATORS` entry that trusts this key.
    pub fn creators_value(&self) -> String {
        format!("p256:{}", self.public_key)
    }
}

impl std::fmt::Debug for StoredCreatorKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StoredCreatorKey")
            .field("name", &self.name)
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

/// The creator keys file.
#[derive(Clone, Default, Serialize, Deserialize)]
pub struct CreatorKeys {
    pub keys: Vec<StoredCreatorKey>,
}

/// Where creator keys are kept: `creator-keys.json` beside the credentials file.
pub fn path(context: &Context) -> PathBuf {
    context.config_dir().join("creator-keys.json")
}

impl CreatorKeys {
    pub fn load(context: &Context) -> Result<Self, Error> {
        let path = path(context);
        match context.files.read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(|error| {
                Error::Credentials(format!("could not parse '{}': {error}", path.display()))
            }),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(Error::Credentials(format!(
                "could not read '{}': {error}",
                path.display()
            ))),
        }
    }

    pub fn save(&self, context: &Context) -> Result<(), Error> {
        let path = path(context);
        let bytes = serde_json::to_vec_pretty(self)?;
        context
            .files
            .write(&path, &bytes, Mode::Private)
            .map_err(|error| {
                Error::Credentials(format!("could not write '{}': {error}", path.display()))
            })
    }

    /// The first key whose ID is in `ids`.
    pub fn find(&self, ids: &[String]) -> Option<&StoredCreatorKey> {
        self.keys.iter().find(|key| ids.contains(&key.id))
    }
}

/// A creator key just made.
pub struct NewCreatorKey {
    pub key: StoredCreatorKey,
    /// Why a hardware key was asked for but a software key was made.
    pub hardware_unavailable: Option<String>,
}

/// The 65-byte uncompressed SEC1 public key of `key`.
pub fn public_sec1(key: &DpopKey) -> Result<Vec<u8>, String> {
    let (x, y) = key.public_coordinates()?;
    let mut sec1 = Vec::with_capacity(65);
    sec1.push(0x04);
    sec1.extend_from_slice(&x);
    sec1.extend_from_slice(&y);
    Ok(sec1)
}

/// The key ID: base64url (no padding) of SHA-256 over the 65-byte public key.
pub fn key_id(sec1: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(sec1))
}

/// Makes a creator key in `keys` and stores it.
pub fn create(context: &Context, name: &str, keys: KeyStore) -> Result<NewCreatorKey, Error> {
    let made = create_key(keys, &*context.entropy).map_err(Error::Credentials)?;
    let sec1 = public_sec1(&made.key).map_err(Error::Credentials)?;
    let key = StoredCreatorKey {
        name: name.to_owned(),
        id: key_id(&sec1),
        public_key: URL_SAFE_NO_PAD.encode(&sec1),
        created_at: context.clock.now(),
        key: StoredKey::from_key(&made.key),
    };
    let mut file = CreatorKeys::load(context)?;
    file.keys.push(key.clone());
    file.save(context)?;
    Ok(NewCreatorKey {
        key,
        hardware_unavailable: made.hardware_unavailable,
    })
}

/// A key grant to create `tenant` on the server at `server`, signed by `key`
/// at `now` (Unix seconds).
pub fn sign_grant(
    key: &DpopKey,
    server: &str,
    tenant: &TenantId,
    now: i64,
) -> Result<String, String> {
    let id = key_id(&public_sec1(key)?);
    let header = json!({ "alg": "ES256", "typ": GRANT_TYPE, "kid": id });
    let claims = json!({
        "iss": format!("key:{id}"),
        "aud": normalise_server(server),
        "tenant_id": tenant.as_str(),
        "iat": now,
        "exp": now + GRANT_LIFETIME_SECONDS,
    });
    let input = format!(
        "{}.{}",
        URL_SAFE_NO_PAD.encode(header.to_string()),
        URL_SAFE_NO_PAD.encode(claims.to_string())
    );
    let signature = key.sign(input.as_bytes())?;
    Ok(format!("{input}.{}", URL_SAFE_NO_PAD.encode(signature)))
}

#[cfg(test)]
mod tests {
    use mttx_api_backend::creation::{GrantCheck, TenantCreators, verify_key_grant};

    use super::*;

    const SERVER: &str = "https://mdm.example.test";
    const NOW: i64 = 1_800_000_000;
    const TENANTS: [&str; 2] = [
        "tnt_01ARZ3NDEKTSV4RRFFQ69G5FAV",
        "tnt_01BX5ZZKBKACTAV9WEVGEMMVRZ",
    ];

    fn software_key(seed: u8) -> DpopKey {
        let mut counter = seed;
        DpopKey::generate_with(|dst| {
            for byte in dst {
                counter = counter.wrapping_mul(31).wrapping_add(7);
                *byte = counter;
            }
        })
        .unwrap_or_else(|error| unreachable!("{error}"))
    }

    #[tear_pbt::test]
    fn a_signed_grant_verifies_on_a_server_that_lists_the_key_and_only_for_its_tenant(
        seed: u8,
        signed_for: bool,
        checked_for: bool,
        elapsed: u16,
    ) {
        let key = software_key(seed);
        let sec1 = public_sec1(&key).unwrap_or_else(|error| unreachable!("{error}"));
        let value = format!("p256:{}", URL_SAFE_NO_PAD.encode(&sec1));
        let creators = TenantCreators::resolve(Some(&value), false)
            .unwrap_or_else(|error| unreachable!("{error}"));
        assert_eq!(creators.key_ids(), vec![key_id(&sec1)]);
        let tenant = |pick: bool| {
            TenantId::parse(TENANTS[usize::from(pick)])
                .unwrap_or_else(|_| unreachable!("the test IDs are valid"))
        };
        let grant = sign_grant(&key, SERVER, &tenant(signed_for), NOW)
            .unwrap_or_else(|error| unreachable!("{error}"));
        let wanted = tenant(checked_for);
        let now = NOW + i64::from(elapsed % 600);
        let verified = verify_key_grant(
            &grant,
            &creators.keys,
            GrantCheck {
                audience: SERVER,
                tenant: &wanted,
                now,
            },
        );
        let valid = signed_for == checked_for && now < NOW + GRANT_LIFETIME_SECONDS;
        assert_eq!(verified.is_ok(), valid, "{verified:?}");
    }
}
