# Tenant Setup

`mttx init {path}`:

- fail if existing configuration is found
- ask the user where to create (either Mattrax Cloud or enter a server URL and use `/api/v1/health` to ensure it's okay, show error if not).
  - ask for tenant name and use it in config and when creating tenant
  - create the tenant in Mattrax server and then set URL into `mattrax.yaml` with the default template.

`mttx validate`:

- resolve and then validate the yaml against our known schema. Highlighting all issues with errors rendered like Rust compile errors so they point to line of issues with clear writeup of what went wrong and how to resolve it.
- This is basically `mttx deployment create`, running full-checks without pushing to server so it can be done offline.
- Resolving the YAML configuration must fail with good error on:
  - missing file path (`!File` and the JSON equilvent)
  - missing secret (from server)
  - Handle `extends` for composing files (allow composing JSON and yaml together)

Allow configuration to be YAML or just raw-JSON (detected on file path extension).

Any configuration property can use `!Secret` or `!File`. For `!File` on a regular field we will inline the value like it was written in yaml (failing on non-text files), instead of the S3 link we do on specically supported fields (like org logo).

`mttx deployment create`:

- resolve and validate the yaml, then push it up to the server as a new deployment. This is a checkpoint of all the Gitops configuration. This just stages the change it must be approved separately.
- we need to ensure all reference secrets exist. This should be done on server. We should clone all encyrpted secrets into the specific deployment as they are strickly versioned.

`mttx deployment approve {version?}`:

- approve a deployment setting it as the primary deployment.

`mttx deployment promote {version}`:

- promote a specific version to production. This could allow for rollback or that sorta thing.

`mttx deployment list`:

- also alias `deployment ls`
- show all deployments and active one

`mttx deployment get {version}`:

- shows all information about a deployment (when created, what it contains, etc.)

`mttx deployment export {version} {path}`:

- allows downloading configuration for a specific deployment to a local path.

`mttx secret list`:

- also alias `secrets ls`
- don't show secret values just that they exist

`mttx secret create {name?}`:

- allow setting secret. name is optional and will be prompted for if not provided.
- allow piping secrets into command `echo SECRET > mttx secret create bruh`, etc.
- replaces an existing secret
- ask user and have flag for creating a new deployment as clone of previous one with secrets updated (this should probs use some ETag type thing so the deployment is created off the previous one???)

`mttx secret delete {name?}`:

- have alias for `secret remove` and `secret rm`.

Secrets should be encrypted using a secret we provide via env var to the running container so if S3 leaks we still have some protection.

---

# Architecture

This section covers how the commands above work against the server: the HTTP API, what goes in the depot and in storage, and how configuration gets from a working tree to an immutable deployment.

## Flow

```
working tree ──resolve──▶ resolved config ──upload files──▶ POST deployments ──▶ pending
 (yaml/json,               (one JSON doc,     (CAS, by          (server validates,     │
  extends, !File,           $file / $secret    sha256)           snapshots secrets)    │ approve
  !Secret)                  references)                                                ▼
                                                                    active ◀──promote── approved
```

1. **Resolve** (client, offline). Parse the entry file, follow `extends`, replace text `!File`s with their contents, hash binary `!File`s, and keep `!Secret`s as references. The output is a single JSON document called the *resolved config*.
2. **Validate** (client and server). Both use the same schema types from `mttx-config`. The client reports errors against source spans. The server reports them against JSON pointers.
3. **Upload files**. The client hashes assets locally, asks the server for upload targets for the hashes it lacks, and uploads only those, in parallel and straight to storage (see [Uploads and downloads](#uploads-and-downloads)).
4. **Create deployment**. The server validates the resolved config again, checks that every referenced file and secret exists, copies the referenced secret ciphertexts into the deployment, and records it as `pending`.
5. **Approve**. A pending deployment becomes `approved` and active.
6. **Promote**. Any approved deployment can become active again. This is how rollback works.

## Configuration resolution (`mttx-config`)

The crate is shared by the CLI and the server.

- **Formats**: `.yaml`/`.yml` or `.json`, chosen by file extension. Both parsers produce the same span-carrying node tree (`Node { value, span, source }`), so `extends`, tag handling and diagnostics are written once. Spans need a YAML parser that keeps positions and tags. `serde_norway::Value` does neither, so evaluate saphyr's marked nodes for this. The JSON form of a tag is a single-key object:

  | YAML | JSON |
  | --- | --- |
  | `!File ./logo.png` | `{ "$file": "./logo.png" }` |
  | `!Secret support-email` | `{ "$secret": "support-email" }` |

  Objects whose only key starts with `$` are reserved.

- **`extends`**: a list of paths relative to the file that declares it. Files are deep-merged key by key. If two files set the same leaf, or an array at the same path, resolution fails and the error points at both locations. Cycles are an error. A file reached twice through different branches is loaded once.

- **`!File`**, on schema fields that are assets (for example `tenant.icon`): the file is hashed, recorded as `{ "$file": { "sha256", "size", "name" } }` and uploaded. On any other string field, the contents are inlined as a string. Non-UTF-8 contents are an error.

- **`!Secret name`**: always a reference to a secret stored on the server. The client never sees secret values. Secrets can only stand in for string fields, because the client can't type-check a value it can't see. This replaces the current `env:`/`file:` sources in `crates/config/src/secret.rs`.

- **Schema types** derive `Deserialize` and `specta::Type`. This gives one source for client validation, server validation, the OpenAPI `ResolvedConfig` schema and the JSON Schema for editors (see the TODO). Every string field is `Text = String | SecretRef` and every asset field is `Asset`. This settles the `Inline<Value>` vs `Reference<Value>` question in the TODO: `!File` text is resolved on the client and `!Secret` is a reference resolved on the server.

- **Diagnostics**: resolution collects every issue instead of stopping at the first. Each issue has a stable `code`, a message, a primary span, optional secondary spans and a `help` line. The CLI renders them with `annotate-snippets` (the crate rustc uses):

  ```
  error[missing-secret]: secret `mttx-support-email` does not exist
    --> mdm/mattrax.yaml:12:12
     |
  12 |     email: !Secret mttx-support-email
     |            ^^^^^^^^^^^^^^^^^^^^^^^^^^ referenced here
     |
     = help: create it with `mttx secret create mttx-support-email`
  ```

- **Secret checks in `mttx validate`**: when the CLI is logged in, it fetches secret names (`GET .../secrets`) and checks references. With `--offline` or no credentials, it skips this check and prints a warning. The server always checks again when a deployment is created.

Note: `config.rs` uses `org:` but `mdm/mattrax.yaml` uses `tenant:`. Use `tenant:`, which matches AGENTS.md.

## Encryption of secrets

- Set `MATTRAX_SECRET_KEY` to 32 random bytes, base64-encoded. In release builds the server refuses to start without it. Debug builds generate `secret.key` in the server's data directory (`--data-dir`).
- Use XChaCha20-Poly1305. Its random 24-byte nonces are safe without a counter. The envelope is `{ "v": 1, "kid": "<first 8 hex of sha256(key)>", "nonce", "ciphertext" }`. With `kid`, a wrong key produces a clear error rather than a failed decryption.
- The associated data is `tenant_id \0 secret_name`, so a ciphertext can't be moved to another tenant or name. Snapshotting a secret into a deployment is therefore a row copy in SQL, with no re-encryption.
- Values are UTF-8 with a 64 KiB limit. The API accepts values but never returns them. Decryption only happens when a deployment is rolled out to devices.
- Key rotation (`MATTRAX_SECRET_KEYS_PREVIOUS`) can come later. The `kid` field already allows it.

## Depot (metadata)

The depot is a typed interface over the SQL database, not a key-value store. Each method is one domain operation, and the backend runs it as a single transaction. Callers never see SQL, keys or serialised records, and the database enforces invariants (uniqueness, foreign keys, "only one active deployment") instead of retry loops in Rust.

`namespace`, `key`, `get`, `put`, `delete`, `list`, `Entry` and the `depot_entries` table are removed.

### Trait

```rust
#[async_trait]
pub trait Depot: Send + Sync {
    fn kind(&self) -> &'static str;
    async fn health(&self) -> Result<(), Error>;

    // Tenants
    async fn tenant_create(&self, tenant: NewTenant, owner: &Email, owner_token: Option<NewPersonalToken>) -> Result<TenantCreate, Error>;
    /// Active tenants only unless include_deleted is set.
    async fn tenant_list_for(&self, email: &Email, include_deleted: bool) -> Result<Vec<Tenant>, Error>;
    /// Active tenants only. A deleted tenant returns None, same as a missing or unauthorised one.
    async fn tenant_get_for(&self, email: &Email, id: &TenantId) -> Result<Option<Tenant>, Error>;
    async fn tenant_delete(&self, id: &TenantId, email: &Email) -> Result<TenantDelete, Error>;
    async fn tenant_restore(&self, id: &TenantId, email: &Email) -> Result<TenantRestore, Error>;
    /// Atomically claims due tenants so only one replica works on each.
    async fn tenant_claim_purge(&self, now: Timestamp, limit: u32) -> Result<Vec<TenantId>, Error>;
    /// Deletes every depot row for a claimed tenant in one transaction.
    async fn tenant_purge_finish(&self, id: &TenantId) -> Result<bool, Error>;

    // Auth: see "Authentication"
    async fn login_create(&self, login: NewLogin) -> Result<LoginId, Error>;
    async fn login_verify(&self, id: &LoginId, code_hmac: &[u8; 32]) -> Result<LoginVerify, Error>;
    async fn session_create(&self, session: NewSession) -> Result<(), Error>;
    async fn session_refresh(&self, proof: RefreshProof, next: NextSessionTokens) -> Result<SessionRefresh, Error>;
    async fn session_revoke(&self, proof: RefreshProof) -> Result<bool, Error>;
    async fn token_authenticate(&self, id: &TokenId, secret_sha256: &[u8; 32]) -> Result<Option<Caller>, Error>;
    async fn personal_token_create(&self, token: NewPersonalToken) -> Result<ApiTokenInfo, Error>;
    async fn personal_token_list(&self, email: &Email) -> Result<Vec<ApiTokenInfo>, Error>;
    async fn personal_token_delete(&self, email: &Email, id: &TokenId) -> Result<bool, Error>;
    // Secrets
    async fn secret_list(&self, tenant: &TenantId) -> Result<Vec<SecretInfo>, Error>;
    async fn secret_put(&self, tenant: &TenantId, name: &SecretName, envelope: &Envelope) -> Result<SecretPut, Error>;
    async fn secret_delete(&self, tenant: &TenantId, name: &SecretName) -> Result<bool, Error>;

    // Deployments
    async fn deployment_create(&self, tenant: &TenantId, deployment: NewDeployment, created_by: &Actor) -> Result<DeploymentCreate, Error>;
    async fn deployment_list(&self, tenant: &TenantId, page: Page) -> Result<DeploymentPage, Error>;
    async fn deployment_get(&self, tenant: &TenantId, version: DeploymentVersion) -> Result<Option<DeploymentDetail>, Error>;
    async fn deployment_secrets(&self, tenant: &TenantId, version: DeploymentVersion) -> Result<Vec<(SecretName, Envelope)>, Error>;
    async fn deployment_approve(&self, tenant: &TenantId, version: DeploymentVersion, force: bool, approved_by: &Actor) -> Result<DeploymentApprove, Error>;
    async fn deployment_promote(&self, tenant: &TenantId, version: DeploymentVersion) -> Result<DeploymentPromote, Error>;
}
```

Methods are named `<resource>_<verb>` so they group together in docs and autocomplete. `Error` is only for infrastructure failures (the connection, a constraint we didn't expect). Expected outcomes the API maps to a 404, 409 or 422 are returned as data in exhaustive enums, so a handler can't forget one:

```rust
pub struct NewDeployment {
    /// Content hash of the resolved config, already written to storage.
    pub config: Sha256,
    pub message: Option<String>,
    pub secrets: Vec<SecretName>,
    pub files: Vec<Sha256>,
    /// Emails from the config's `accounts:`; stored for `tenant_accounts`.
    pub accounts: Vec<Email>,
}

pub enum TenantCreate {
    Created { tenant: Tenant, owner_token: Option<ApiTokenInfo> },
    EmailLimitReached { max: u32 },
}

pub enum TenantDelete {
    Deleted(Tenant),
    /// Missing, not an account, or already deleted.
    NotFound,
}

pub enum TenantRestore {
    Restored(Tenant),
    /// Missing, not an account, or purged.
    NotFound,
    /// The tenant is active already.
    NotDeleted,
    /// Past the 30-day window or a purge has begun.
    Expired,
}

pub enum DeploymentCreate {
    Created(Deployment),
    TenantNotFound,
    MissingSecrets(Vec<SecretName>),
    MissingFiles(Vec<Sha256>),
}

pub enum DeploymentApprove {
    Approved(Deployment),
    NotFound,
    NotPending,
    /// The active deployment changed since this one was created.
    StaleBase { base: Option<DeploymentVersion>, active: Option<DeploymentVersion> },
}

pub enum DeploymentPromote { Promoted(Deployment), NotFound, NotApproved }
pub enum SecretPut { Created(SecretInfo), Replaced(SecretInfo) }
```

The depot's arguments and records use the types from `mttx-domain` (see below), so handlers pass values straight through without converting them.

### Shared domain types (`crates/domain`, `mttx-domain`)

The types the depot, the API, the config crate and the CLI all talk about live in one small crate, so each rule is written once:

- **Identifiers and values**: `TenantId`, `TokenId`, `SessionId`, `LoginId`, `DeploymentVersion`, `SecretName`, `Sha256`, `Timestamp` and `Email`. Each has a checked constructor (`SecretName::parse`, `Sha256::from_hex`, ...) and implements `FromStr`, `Display`, `Serialize`/`Deserialize` (deserialising checks the value) and `specta::Type` (a documented string or integer). An invalid name is rejected in the same way whether it comes from YAML, a CLI argument, a request body or a database row.
- **Records**: `Tenant`, `Deployment`, `DeploymentDetail`, `DeploymentStatus`, `Actor`, `Account`, `SecretInfo`, `FileInfo`, `ApiTokenInfo`, `TokenKind` and `TokenInfo`.
- **`Envelope`**: an encrypted secret, as opaque bytes. The crate defines the type; encrypting and decrypting stay in `mttx-api-backend`, which holds the key.

What stays out of the crate:

- **Behaviour and I/O**: no sqlx, HTTP or crypto. The dependencies are only `serde`, `specta`, `ulid` and `time`, so the CLI can use the crate cheaply. Database backends convert columns to these types themselves.
- **Depot inputs and outcomes** (`NewDeployment`, `DeploymentCreate`, `LoginVerify`, ...) stay in `mttx-depot`, because they describe the depot's contract.
- **API request and response bodies** stay in `mttx-api`. Examples are `NewApiToken` and `NewSession`, which carry raw tokens, and request structs like `{ email }`. They embed domain types instead of redefining them.

Dependency direction: `mttx-domain` ← `mttx-config`, `mttx-depot`, `mttx-api` ← `mttx-api-backend`, `mttx`. `mttx-depot` and `mttx-api` never depend on each other.

### Schema

```sql
CREATE TABLE tenants (
  id               TEXT PRIMARY KEY,         -- tnt_<ulid>
  name             TEXT NOT NULL,
  latest_version   INTEGER NOT NULL DEFAULT 0, -- last allocated deployment version
  active_version   INTEGER NULL,             -- FK to deployments(tenant_id, version)
  created_at       TEXT NOT NULL,
  deleted_at        TEXT NULL,               -- set on soft delete; purge due at deleted_at + 30 days
  purge_started_at  TEXT NULL                -- set when a worker claims the purge; stale after an hour
);

CREATE TABLE deployments (
  tenant_id     TEXT NOT NULL REFERENCES tenants(id),
  version       INTEGER NOT NULL,
  base_version  INTEGER NULL,                -- tenants.active_version when created
  status        TEXT NOT NULL CHECK (status IN ('pending', 'approved')),
  config_sha256 TEXT NOT NULL,               -- storage key of the resolved config
  message       TEXT NULL,
  created_at    TEXT NOT NULL,
  created_by    TEXT NOT NULL,               -- Actor, encoded
  approved_at   TEXT NULL,
  approved_by   TEXT NULL,                   -- Actor, encoded
  PRIMARY KEY (tenant_id, version)
);

-- The `accounts:` of each deployment, recorded when it is created.
CREATE TABLE deployment_accounts (
  tenant_id TEXT NOT NULL,
  version   INTEGER NOT NULL,
  email     TEXT NOT NULL,
  PRIMARY KEY (tenant_id, version, email),
  FOREIGN KEY (tenant_id, version) REFERENCES deployments(tenant_id, version)
);

CREATE TABLE secrets (
  tenant_id  TEXT NOT NULL REFERENCES tenants(id),
  name       TEXT NOT NULL,
  envelope   BLOB NOT NULL,                  -- encrypted, see "Encryption of secrets"
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL,
  PRIMARY KEY (tenant_id, name)
);

-- Copied from `secrets` when a deployment is created. Never updated.
CREATE TABLE deployment_secrets (
  tenant_id TEXT NOT NULL,
  version   INTEGER NOT NULL,
  name      TEXT NOT NULL,
  envelope  BLOB NOT NULL,
  PRIMARY KEY (tenant_id, version, name),
  FOREIGN KEY (tenant_id, version) REFERENCES deployments(tenant_id, version)
);

CREATE TABLE files (
  tenant_id  TEXT NOT NULL REFERENCES tenants(id),
  sha256     TEXT NOT NULL,
  size       INTEGER NOT NULL,
  created_at TEXT NOT NULL,
  PRIMARY KEY (tenant_id, sha256)
);

CREATE TABLE deployment_files (
  tenant_id TEXT NOT NULL,
  version   INTEGER NOT NULL,
  sha256    TEXT NOT NULL,
  PRIMARY KEY (tenant_id, version, sha256),
  FOREIGN KEY (tenant_id, version) REFERENCES deployments(tenant_id, version),
  FOREIGN KEY (tenant_id, sha256) REFERENCES files(tenant_id, sha256)
);
```

MySQL uses the same tables with `VARCHAR`/`LONGBLOB`/`DATETIME(6)` types and `utf8mb4_bin`. Timestamps are stored in UTC.

### How the operations work

- **`deployment_create`**, in one transaction:
  1. `UPDATE tenants SET latest_version = latest_version + 1 WHERE id = ?`, then read back the new version and `active_version`. This locks the tenant row (MySQL) or the database (SQLite with `BEGIN IMMEDIATE`), so concurrent creates get distinct versions.
  2. Insert the `deployments` row with `base_version = active_version` and `created_by`, and insert its `accounts` into `deployment_accounts`.
  3. `INSERT INTO deployment_secrets SELECT ... FROM secrets WHERE tenant_id = ? AND name IN (...)`, and do the same for `deployment_files` from `files`.
  4. If fewer rows were copied than names or hashes requested, roll back and return `MissingSecrets`/`MissingFiles` with the difference.

  Nothing is written if a check fails, so version numbers have no gaps. The snapshot and the missing-secret check are the same statement, so a secret deleted mid-request can't slip through.
- **`deployment_approve`**, in one transaction:
  1. `UPDATE deployments SET status = 'approved', approved_at = ? WHERE tenant_id = ? AND version = ? AND status = 'pending'`.
  2. `UPDATE tenants SET active_version = ? WHERE id = ? AND active_version IS ?` (`<=>` on MySQL), with the deployment's `base_version`. The `AND active_version IS ?` condition is dropped when `force` is set.
  3. If the tenant update applied, `DELETE FROM tenant_accounts WHERE tenant_id = ?` then `INSERT ... SELECT email FROM deployment_accounts WHERE tenant_id = ? AND version = ?`. This is what switches a person's access when the active configuration changes.
  4. If either update affects zero rows, roll back and read the row again to work out which outcome to return.
- **`deployment_promote`**: updates `active_version` in the same transaction as the `tenant_accounts` replacement from the promoted deployment's `deployment_accounts`.
- **`secret_put`**: an upsert. Comparing the `created_at` that comes back with the current time tells `Created` and `Replaced` apart, or the backend can try an insert and fall back to an update.
- **`session_refresh`**: one transaction. If `refresh_tokens.used_at` is set, revoke the session and return `Reused`. Otherwise mark the token used and insert the next refresh token and access token. Two concurrent refreshes of the same token: one succeeds, the other sees it used and revokes the session, which is why the CLI serialises them.
- **`token_authenticate`**: a personal token checks `api_tokens` with `kind = 'personal'`; an access token joins `sessions` and requires `revoked_at IS NULL` and `sessions.expires_at > now`.
- **`tenant_delete`**: `UPDATE tenants SET deleted_at = ? WHERE id = ? AND deleted_at IS NULL AND EXISTS (SELECT 1 FROM tenant_accounts WHERE tenant_id = ? AND email = ?)`. No data is touched. Login tokens are email-wide and stay valid for other tenants.
- **`tenant_restore`**: in one transaction, check the caller is in `tenant_accounts`, then `UPDATE tenants SET deleted_at = NULL WHERE id = ? AND deleted_at IS NOT NULL AND purge_started_at IS NULL AND deleted_at > ?`. Refuse with `Expired` once the window has passed or a purge has started.
- **`tenant_claim_purge`**: in one transaction, finds up to `limit` tenants with `deleted_at <= now - 30 days` and (`purge_started_at IS NULL` or `purge_started_at < now - 1 hour`), and claims each with `UPDATE tenants SET purge_started_at = ? WHERE id = ? AND (purge_started_at IS NULL OR purge_started_at < ?)`, skipping any row another replica claimed first. Returns the claimed ids.
- **`tenant_purge_finish`**: deletes the tenant's rows in one transaction (deployments, deployment secrets/files/accounts, secrets, files, tenant accounts, the tenant). Storage is deleted before this; if storage deletion fails, the claim goes stale after an hour and is retried. All deletes are idempotent.
- **`file_missing`**: one `SELECT sha256 FROM files WHERE tenant_id = ? AND sha256 IN (...)`, with the difference computed in Rust. The upload flow then checks the remaining hashes against storage with `head` before issuing upload targets.

### Migrations

Each backend keeps an ordered list of SQL migrations (`migrations/0001_init.sql`, ...) included with `include_str!` and recorded in a `schema_migrations` table. They are applied at startup inside a transaction, as `connect` does today. This avoids `sqlx::migrate!`, in line with the TODO's preference for fewer macros. SQLite and MySQL each have their own files, because the dialects differ (`ON CONFLICT` vs `ON DUPLICATE KEY`, `IS` vs `<=>`, column types).

### Testing

`mttx-depot` exposes one conformance suite (`mttx_depot::conformance::run(&dyn Depot)`) that both backends run: SQLite in memory, MySQL when `MATTRAX_TEST_MYSQL_URL` is set. It covers the behaviour that is easy to get wrong in one dialect: version allocation, the stale-base check, the missing-secret rollback and `force`. Each case tests our logic, not sqlx.

## Storage (immutable blobs)

| Key | Contents |
| --- | --- |
| `tenants/{tenant_id}/files/sha256/{hex}` | Uploaded asset, content-addressed |
| `tenants/{tenant_id}/configs/sha256/{hex}.json` | Resolved config, content-addressed |

The resolved config is written to storage before `deployment_create` runs, so a failed create leaves at most an unreferenced blob and never a half-written deployment. A redeploy points at the same config hash and doesn't copy it. Secret snapshots live in `deployment_secrets` rather than in storage: they are small, and copying them in the same transaction as the deployment insert is what makes the missing-secret check reliable. They are still encrypted, so a database leak doesn't expose them.

Devices could later read these objects directly from S3 or a CDN (see the TODO). Files are scoped per tenant, so one tenant can't probe whether another tenant has uploaded a given hash. Uploads bypass the server where the backend allows it. See below.

## Uploads and downloads

Uploads are the slowest part of `mttx deployment create`, so the client works out exactly which bytes the server lacks and sends nothing else. The client sends bytes straight to storage when possible, and transfers run in parallel.

### Steps in `mttx deployment create`

1. **Validate first.** Resolve and fully validate the configuration, including the secret check, before uploading anything. An invalid configuration fails fast and wastes no bandwidth.
2. **Collect unique assets.** Gather every asset `!File` and remove duplicates by canonical path. Two paths with the same contents are removed after hashing.
3. **Hash in parallel.** Hash files on a blocking thread pool sized to the CPU count. Files are streamed in 1 MiB chunks and never fully loaded into memory. Hashes are cached in the user cache directory (for example `~/Library/Caches/mattrax/hashes.json`), keyed by canonical path, size and modification time, so unchanged installers aren't hashed again. The cache lives outside the repository, so it never needs a `.gitignore` entry.
4. **Ask what is missing, in one call.** `createFileUploads` takes `[{ sha256, size }]`, up to 1,000 per request. The server returns an upload target only for hashes it doesn't have:
   - A hash already in the tenant's `files` table is skipped.
   - A hash missing from the table gets a `Storage::head` lookup, with the lookups run concurrently. If the blob exists with the right size, for example after an earlier run was interrupted, the server records it and skips it.
   - Everything else gets a short-lived upload target: a single `PUT` for files up to 5 GiB, or a multipart upload for larger files on S3 storage (see [Large files](#large-files)).

   A re-run after a failure only sends what didn't finish. A deployment that changes nothing but YAML uploads no files.
5. **Upload in parallel.** Up to `--jobs` transfers run at once (default 8, also `MTTX_UPLOAD_JOBS`). Multipart parts share the same pool:
   - The largest files start first, so one big installer doesn't start last and hold up the finish. Parts of a multipart upload are scheduled as soon as the target is created, largest remaining parts first.
   - Bodies stream from disk with an exact `Content-Length`.
   - Network errors and `5xx` responses are retried three times with exponential backoff and jitter.
   - If targets expire mid-run (a `403` from S3 or the server), the client asks `createFileUploads` once more for the files that are left (for multipart, it requests fresh part URLs).
   - After all parts of a multipart upload succeed, the client calls the complete endpoint with the part ETags. If the upload is cancelled with Ctrl-C or fails for good, it calls the abort endpoint best effort.
   - Progress is one overall bar plus a line per active file. Ctrl-C stops in-flight uploads and exits without creating a deployment.
6. **Create the deployment.** The resolved config is small and goes inline in `createDeployment`. The server stores it by content hash, so an unchanged config costs nothing. Uploads that went straight to S3 never pass through the server, so before calling `deployment_create`, the server looks up each referenced hash that isn't recorded yet (`Storage::head`) and records the ones that exist. Anything still missing is returned as `422 missing-files`.

### Upload targets

```rust
/// Where and how to upload one file. The client sends exactly this request; it does not build URLs itself.
enum UploadTarget {
    /// One presigned `PUT`, for files up to 5 GiB.
    Single(SingleUpload),
    /// A multipart upload, for larger files on S3 storage.
    Multipart(MultipartUpload),
}

struct SingleUpload {
    sha256: Sha256,
    url: String,
    /// Headers that must be sent unchanged, because they are covered by the signature.
    headers: BTreeMap<String, String>,
    expires_at: Timestamp,
}

struct MultipartUpload {
    sha256: Sha256,
    size: u64,
    /// Opaque to the client. Encodes the tenant, sha256, size, S3 upload id and expiry under an HMAC.
    upload_id: String,
    part_size: u64,
    part_count: u32,
    expires_at: Timestamp,
}
```

The client handles every target the same way, so it doesn't need to know which storage backend the server uses.

- **S3 storage**: presigned S3 `PutObject` URLs, valid for 15 minutes, for files up to 5 GiB. The signature covers `content-length` and `x-amz-checksum-sha256` (the base64 digest), so S3 itself rejects a body that doesn't match its hash. A content-addressed key can never hold the wrong bytes, and the server never has to read the upload.
- **Filesystem storage**: the server signs its own URLs, which point at `PUT /api/v1/blobs/{token}`. The token is `base64url(payload).base64url(hmac)`, where the payload is `{ op, tenant, sha256, size, exp }`. The HMAC key is derived from `MATTRAX_SECRET_KEY` with HKDF (`info = "mattrax blob url v1"`), so the encryption key is never used directly. The route checks the token, then streams the body to a temporary file while hashing it, checks the size and hash, and atomically renames the file into its content-addressed key. When storage is S3, the route stays in the OpenAPI document but returns `404 blob-route-disabled`.
- URLs are absolute and built from `MATTRAX_PUBLIC_URL`. When it isn't set, the server builds them from the listen address. Per-tenant domains (see the TODO) will need the same setting.

### Large files

S3 limits a single `PutObject` to 5 GiB. Larger files on S3 storage use a multipart upload:

1. `createFileUploads` returns a `MultipartUpload` target. The server chooses `part_size` so there are at most 10,000 parts and each part is at least 5 MiB (for example 64 MiB, scaled up for very large files). The S3 object limit of 5 TiB is the server's maximum file size; larger files get `413 file-too-large`.
2. `POST /tenants/{tenant}/files/uploads/{upload_id}/parts` with `{ parts: [part_number] }` returns presigned `UploadPart` requests, each signed with the part's `content-length` and its own `x-amz-checksum-sha256`. The client can request parts in batches as it is ready to send them.
3. The client uploads parts in parallel, out of order if needed, and collects each `ETag`. It retries individual parts on failure.
4. `POST /tenants/{tenant}/files/uploads/{upload_id}/complete` with `{ parts: [{ part_number, etag }] }` completes the S3 upload. The server checks every part number is present, calls `CompleteMultipartUpload`, then streams the finished object once to verify its full sha256 (per-part checksums alone cover each part, not the whole file). On a mismatch it deletes the object and returns `422 hash-mismatch`. On success it records the file and returns `200 FileInfo`.
5. `DELETE /tenants/{tenant}/files/uploads/{upload_id}` aborts the upload. The CLI calls it best effort on failure or Ctrl-C. Operators should also set an S3 bucket lifecycle rule that aborts incomplete multipart uploads after a day, for clients that die without aborting.

`upload_id` is an HMAC-signed token containing the S3 upload id, tenant, sha256, size and expiry (24 hours), using the same derived key as blob URLs. The server therefore holds no multipart state of its own and can validate every part, complete or abort request. If a part URL expires, the client requests a new one for the same upload. Multipart uploads are not resumed across CLI runs in the first version: a re-run starts a new upload, and the lifecycle rule cleans up the old one.

Filesystem storage needs no multipart: its blob route already streams an arbitrarily large body to a temporary file while hashing it, then renames it into place. So `MultipartUpload` is only returned when the backend is S3.

### S3-compatible storage requirements

Direct uploads rely on the storage provider enforcing integrity, so an S3-compatible provider must:

- accept SigV4 presigned `PutObject`, `GetObject` and `UploadPart` requests, and path-style addressing;
- honor the signed `Content-Length` and `x-amz-checksum-sha256` headers on `PutObject` and `UploadPart`, rejecting a body whose size or sha256 doesn't match;
- support multipart uploads with parts from 5 MiB to 5 GiB, up to 10,000 parts, objects up to the desired limit, and aborted uploads;
- support server-side `CreateMultipartUpload`, `CompleteMultipartUpload`, `AbortMultipartUpload` and `ListParts` calls with the configured credentials.

If a provider doesn't meet these requirements, use filesystem storage behind the server instead of direct S3 uploads; the server's blob route checks the hash itself. There is no per-provider fallback flag.

Downloads for `mttx deployment export` work the same way. `createFileDownloads` returns presigned `GetObject` URLs, or `GET /api/v1/blobs/{token}` for filesystem storage. They run in parallel with the same `--jobs` limit, and files already in the export directory with a matching hash are skipped.

### Storage trait additions

```rust
/// Size of a stored file, or None when it doesn't exist.
async fn head(&self, key: &str) -> Result<Option<FileInfo>, Error>;

/// Stream a body into `key`, failing without writing anything if its size or sha256 don't match.
async fn put_verified(&self, key: &str, body: BoxStream<'_, io::Result<Bytes>>, expect: Expected) -> Result<(), Error>;

/// A presigned request, or None when the backend can't presign (the server then signs its own URL).
fn presign(&self, request: Presign) -> Result<Option<PresignedRequest>, Error>;

/// Start a multipart upload. Unsupported on filesystem storage.
async fn multipart_create(&self, key: &str, expect: Expected) -> Result<MultipartUpload, Error>;
fn presign_part(&self, upload: &MultipartUpload, part: PartSpec) -> Result<PresignedRequest, Error>;
/// Complete the upload, verify the full object's size and sha256, and delete it on mismatch.
async fn multipart_complete(&self, upload: &MultipartUpload, parts: &[UploadedPart]) -> Result<(), Error>;
async fn multipart_abort(&self, upload: &MultipartUpload) -> Result<(), Error>;

/// Delete every object under prefix, including aborting incomplete multipart uploads. Idempotent.
async fn delete_prefix(&self, prefix: &str) -> Result<(), Error>;
```

`Presign` is `Put { key, size, sha256, expires_in }`, `Get { key, expires_in }` or `UploadPart { upload, part_number, size, sha256, expires_in }`. `put_verified` replaces whole-body `put` for uploads, which removes the 512 MiB buffering limit.
## Authentication

Signing in and access to tenants are separate. A login identifies a **person by email**. The email can then access every tenant whose active configuration lists it under `accounts:`. Tokens belong to the email, not to a tenant, so one login works across all your tenants.

There are two kinds of bearer credential:

- **Mattrax tokens** (`mttx_...`): access tokens, refresh tokens and personal tokens. Issued by the login, refresh or token endpoints.
- **GitHub Actions OIDC tokens**: verified directly on each request against the tenant's CI rules. There is no exchange step. See [GitHub Actions (OIDC)](#github-actions-oidc).

Creating a tenant also accepts the **admin token** (`MATTRAX_ADMIN_TOKEN`), a server setting, in `admin` registration mode. See [Registration](#registration-creating-a-tenant).

### Tenant access is configuration

`accounts:` in a tenant's configuration decides which emails can access that tenant. Removing someone is a reviewed, approved change like any other:

```yaml
accounts:
  - name: Oscar Beaumont
    email: oscar@acme.example
```

- A login only proves the email. It grants access to nothing by itself.
- The server keeps a `tenant_accounts` table (tenant id, email). It is filled from `deployment_accounts` when a deployment becomes active, so every request can check access with one lookup. A deployment that removes someone revokes their access to that tenant on approval or promotion. Their login stays valid for other tenants.
- A tenant's first deployment has no accounts before approval. Until then the owner email given to `createTenant` is the only account. `tenant_accounts` is seeded with it and replaced by the first approved deployment's `accounts:`. `mttx init` writes the owner into the template's `accounts:` so it is kept.
- A request for a tenant that doesn't exist, or that the account has no access to, returns `404 tenant-not-found` either way. An account can't use it to probe which tenants exist.

### Email sign-in

Sign-in happens entirely in the terminal: no browser, no redirect. It works over SSH, and an agent can relay the code from a human. The server emails a one-time code and the CLI exchanges it for a session.

```
mttx                                         server                                   mail
 │ POST /auth/login {email}              ──▶ store HMAC(code), send in background ──▶ "Your code is 482 913"
 │ ◀── 202 {login_id, expires_at}
 │ (prompt for code)
 │ POST /auth/login/{login_id}/verify    ──▶ check code, consume login, create session
 │     {code}
 │ ◀── 201 NewSession {account, tokens: {access_token, refresh_token, ...}}
```

- **Any valid email may start a login.** The code proves ownership. The resulting session may have access to no tenants yet, which is fine: it is enough to create a tenant in `open` mode or to be added to one later.
- **Codes**: six digits, valid for 10 minutes, one use. Only `HMAC(server key, login_id ‖ code)` is stored, with the HMAC key derived from `MATTRAX_SECRET_KEY` by HKDF.
- **Attempt limit**: five wrong codes consume the login, so guessing a six-digit code has odds of 5 in 1,000,000 per email sent. The wrong-code error reports how many attempts are left.
- **No account enumeration**: `startLogin` returns the same `202` for every email and takes about the same time, because the email is sent in the background.
- **Rate limits**: at most 5 emails per address per hour and 20 `startLogin` calls per client IP per hour. Excess calls get `429 too-many-requests` with `Retry-After`. Counters live in memory, which is enough for one server process.
- **Email delivery**: set `MATTRAX_SMTP_URL` (`smtps://user:pass@host:465`) and `MATTRAX_EMAIL_FROM`. `MATTRAX_SMTP_URL=log:` writes the email to the server log instead, for local development. Without either setting, email login is off: `startLogin` returns `403 email-login-disabled` and `getHealth` reports `login: "token-only"`. People then use `mttx auth login --token` with a personal token. Open registration requires email login, so it is unavailable in this mode.
- A browser-based device flow (RFC 8628) can be added beside this when SSO providers arrive (see the TODO about federation), because SSO needs a browser redirect. The session endpoints don't change when it does.

### Sessions, access tokens and refresh tokens

A successful email login creates a **session** and returns a token pair:

- **Access token** (`mttx_at_<id>_<secret>`): valid for 15 minutes. Sent as `Authorization: Bearer`. It names a session.
- **Refresh token** (`mttx_rt_<id>_<secret>`): valid until the session expires, 30 days after login. A session is never extended, so users sign in again every 30 days.

Each refresh token can be used **once**. `POST /auth/refresh` consumes it and returns a new access token and a new refresh token in one transaction. Presenting a refresh token that was already used is treated as theft: the whole session is revoked, including its current access token and the newest refresh token, and the request gets `401 refresh-token-reused`. That way, if someone copies a refresh token, either they use it and the real client's next refresh fails, or the real client uses it and the thief's attempt fails. Both cases lock the session and force a fresh login.

The CLI handles this automatically:

- It stores the pair and refreshes shortly before the access token expires, or after a `401`.
- Refreshes are serialised with a file lock on the credentials file, and concurrent requests wait for the one refresh. Otherwise two requests would spend the same single-use refresh token and revoke the session.
- The new pair is written atomically. If the process crashes after the server rotated the token but before the file is written, the next refresh sees `refresh-token-reused` and the user signs in again. That's rare, and keeping single-use strict is worth it.

Other token rules:

- All tokens are random, 32-byte secrets in base32, so only `sha256(secret)` is stored. The `mttx_` prefix lets GitHub secret scanning and similar tools recognise leaked tokens. The id in the token finds the database row.
- **Personal tokens** (`mttx_pat_<id>_<secret>`) are for scripts and CI outside GitHub. They are created with a name and an expiry of at most one year, belong to the creating email, inherit that email's tenant access, and are revoked by deleting the row. They have no refresh token.
- **Revocation**: deleting a token row revokes that token. Logging out revokes the session, which invalidates its access and refresh tokens. Expired rows are cleaned up lazily.
- **Tracking**: `last_used_at` is updated at most once a minute per token, so authentication doesn't write on every request.

### Registration (creating a tenant)

`createTenant` is how every tenant is made, on Cloud and self-hosted alike. `MATTRAX_REGISTRATION` controls who may call it:

| `MATTRAX_REGISTRATION` | Who can create a tenant | Typical use |
| --- | --- | --- |
| `disabled` (default) | Nobody | A self-hosted server whose tenant already exists |
| `admin` | Callers with the **admin token** (`MATTRAX_ADMIN_TOKEN`, required in this mode) | Self-hosting. The operator runs `mttx init` once |
| `open` | Any signed-in account | Mattrax Cloud |

- **`open`**: the caller signs in with an email code first, then calls `POST /tenants { name }`. The tenant's owner is the caller's email. It is inserted into `tenant_accounts` and returned as `201 Tenant`. There is no separate sign-up service or browser handoff on Cloud; Cloud is the same server with `MATTRAX_REGISTRATION=open`. Open mode refuses to start unless email delivery is configured, and limits each email to 5 tenants. `getHealth` reports the mode.
- **`admin`**: the operator sends `POST /tenants { name, owner_email }` with `Authorization: Bearer <admin token>`. The response is `201 { tenant, owner_token }`, where `owner_token` is a personal token for the owner email, so the operator can start working without email configured. It is the only place `createTenant` issues a token.
- **`disabled`**: `createTenant` returns `403 registration-disabled`, and `getHealth` reports that, so `mttx init` fails before asking anything.

### Three entry points, one login

| Situation | Command | What happens |
| --- | --- | --- |
| New tenant | `mttx init [path]` | Fails if `mattrax.yaml` exists, suggesting `mttx auth login` instead. Otherwise it asks for Cloud or a server URL, calls `getHealth`, then follows the registration mode: **open** → if not signed in, email login; then asks the tenant name and calls `createTenant`. **admin** → admin token, tenant name and owner email; calls `createTenant` and stores `owner_token`. It writes `mattrax.yaml` with `tenant.id`, `tenant.server` (omitted for Cloud) and the owner in `accounts:` |
| Existing configuration, for example a freshly cloned repository | `mttx auth login` | Reads `tenant.server` from `mattrax.yaml` in the current directory or its parents, signs in by email, and checks that the tenant id in the file is in the account's tenant list, warning if not |
| Existing tenant, no repository | `mttx auth login --server <url>` (and `mttx auth status` to list accessible tenants), then `mttx deployment export --tenant <id> <version> <dir>` | Signs in, then writes out the active configuration, which is a valid starting repository |

All three use one CLI module, `signin`: request a code, prompt with retries on wrong codes, store the session. Only `mttx init` in `admin` mode uses a personal token instead.

### What a credential may do

**Only an account credential can approve or promote.** Account credentials are an access token from email login or a personal token. GitHub OIDC tokens can read, create deployments, create and update secrets, and upload files, but `approveDeployment` and `promoteDeployment` return `403 approval-requires-account`. CI can stage a change; a person has to put it live, in keeping with "humans stay in control".

Deployments record `created_by` and `approved_by` as an `Actor`. For people it is the account email. For GitHub it is the full CI context: repository, ref, environment, workflow, run id and commit sha. `mttx deployment get` shows who did what.

### GitHub Actions (OIDC)

CI sends its GitHub OIDC token directly as `Authorization: Bearer <token>`. There is no exchange endpoint. On each request to a tenant route, `TenantAuth`:

1. verifies the token's signature against GitHub's JWKS (cached) and checks `iss`, `aud` and `exp`. `aud` must equal the server's public URL (`MATTRAX_PUBLIC_URL`);
2. checks the token's claims against the `tenant.ci.github` rules in **that tenant's active deployment**:

   ```yaml
   tenant:
     ci:
       github:
         - repository: acme/mdm
           ref: refs/heads/main    # optional: only this branch or tag
           environment: production # optional: only jobs using this GitHub Environment
   ```

   - `repository` is required and compared case-insensitively.
   - `ref` and `environment`, when set, must match the token's `ref` and `environment` claims exactly. A rule with `environment` only matches jobs that target that GitHub Environment, so ordinary jobs are refused.
   - A token can match any rule in the list; matching rules of another tenant don't count.

Verifying directly is better than exchanging for a Mattrax token:

- **No extra round trip** per job. The CLI fetches a GitHub OIDC token once, caches it in memory until shortly before it expires, and sends it on requests. The server only needs a cached JWKS check, so CI is faster and there are no short-lived tokens to store.
- **Richer audit**: the deployment's `created_by` is the actual repository, ref, environment, workflow, run and sha, not just "a CI token".
- **Immediate changes**: adding or removing a repository, branch, or environment takes effect on the next request once the deployment is approved or promoted. Nothing has to expire or be found and revoked.
- **Per tenant naturally**: the same token is checked against each tenant's own rules. No tenant is baked into a token.

The first deployment, the one adding CI rules, must be created by a person. When `ACTIONS_ID_TOKEN_REQUEST_URL` is set and no other token is configured, the CLI requests an OIDC token with the server URL as audience automatically. GitHub OIDC tokens are accepted only on tenant routes; account endpoints (`/auth/*` and `GET /tenants`) require a Mattrax token.

### Middleware

- `AdminAuth` (`security::Bearer<AdminToken>`) guards the admin form of `createTenant`, comparing in constant time.
- `AccountAuth` (`security::Bearer<ApiToken>`) guards `/auth/session`, `/auth/tokens` and the account form of `createTenant`. It accepts access and personal tokens, rejects refresh tokens and GitHub OIDC, checks expiry and, for access tokens, that the session is not revoked. It provides `AccountCaller { email, token, session: Option<SessionId> }`.
- `TenantAuth` guards every `/tenants/{tenant}/...` route except `restoreTenant`. It accepts a Mattrax access or personal token (then checks `tenant_accounts`) or a GitHub OIDC token (then checks the tenant's active CI rules), and provides `Caller { actor, credential }` to handlers. `restoreTenant` uses `AccountAuth` and checks the preserved `tenant_accounts` itself, because the tenant is deleted.

A missing, malformed, unknown, expired, revoked or not-allowed credential returns a `Problem` with `401 unauthorized` and a `WWW-Authenticate: Bearer` header . An account without access to the tenant gets `404 tenant-not-found`; a GitHub token not matched by any CI rule gets `403 github-not-allowed`. `refresh-token-reused` is also `401`. Both OpenAPI security schemes (`bearerAuth` and `adminAuth`) document which endpoints accept what.

### Depot additions

```sql
CREATE TABLE logins (
  id         TEXT PRIMARY KEY,      -- lgn_<ulid>
  email      TEXT NOT NULL,
  code_hmac  BLOB NOT NULL,
  attempts   INTEGER NOT NULL DEFAULT 0,
  created_at TEXT NOT NULL,
  expires_at TEXT NOT NULL,
  used_at    TEXT NULL
);

CREATE TABLE sessions (
  id         TEXT PRIMARY KEY,      -- ses_<ulid>
  email      TEXT NOT NULL,
  created_at TEXT NOT NULL,
  expires_at TEXT NOT NULL,         -- login time + 30 days; never extended
  revoked_at TEXT NULL
);

CREATE TABLE refresh_tokens (
  id            TEXT PRIMARY KEY,   -- rt_<ulid>
  session_id    TEXT NOT NULL REFERENCES sessions(id),
  secret_sha256 BLOB NOT NULL,
  created_at    TEXT NOT NULL,
  expires_at    TEXT NOT NULL,
  used_at       TEXT NULL
);

CREATE TABLE api_tokens (
  id            TEXT PRIMARY KEY,   -- at_<ulid> or pat_<ulid>
  kind          TEXT NOT NULL CHECK (kind IN ('access', 'personal')),
  email         TEXT NOT NULL,
  session_id    TEXT NULL REFERENCES sessions(id),  -- access tokens only
  name          TEXT NULL,                          -- personal tokens only
  secret_sha256 BLOB NOT NULL,
  created_at    TEXT NOT NULL,
  expires_at    TEXT NOT NULL,
  last_used_at  TEXT NULL,
  CHECK ((kind = 'access') = (session_id IS NOT NULL))
);

-- Who can access a tenant. Derived from configuration, never edited by hand.
CREATE TABLE tenant_accounts (
  tenant_id TEXT NOT NULL REFERENCES tenants(id),
  email     TEXT NOT NULL,
  PRIMARY KEY (tenant_id, email)
);

-- The `accounts:` of each deployment, recorded at create time.
CREATE TABLE deployment_accounts (
  tenant_id TEXT NOT NULL,
  version   INTEGER NOT NULL,
  email     TEXT NOT NULL,
  PRIMARY KEY (tenant_id, version, email),
  FOREIGN KEY (tenant_id, version) REFERENCES deployments(tenant_id, version)
);

ALTER TABLE deployments ADD COLUMN created_by  TEXT NOT NULL;
ALTER TABLE deployments ADD COLUMN approved_by TEXT NULL;
```

(These go into the initial migration. They are written as `ALTER`s here only to show what is new.)

```rust
async fn login_create(&self, login: NewLogin) -> Result<LoginId, Error>;
/// Checks the code and consumes the login in one transaction:
/// `UPDATE logins SET used_at = ? WHERE id = ? AND used_at IS NULL AND expires_at > ? AND attempts < 5 AND code_hmac = ?`,
/// and on a miss increments `attempts` instead.
async fn login_verify(&self, id: &LoginId, code_hmac: &[u8; 32]) -> Result<LoginVerify, Error>;

pub enum LoginVerify {
    Verified { email: Email },
    WrongCode { attempts_left: u8 },
    /// Expired, already used, out of attempts or unknown. Deliberately indistinguishable.
    Gone,
}

async fn session_create(&self, session: NewSession) -> Result<(), Error>;
/// One transaction. Marks the refresh token used and inserts the next refresh token
/// and a new access token. If the refresh token was already used, revokes the session
/// and returns `Reused`.
async fn session_refresh(&self, proof: RefreshProof, next: NextSessionTokens) -> Result<SessionRefresh, Error>;

pub enum SessionRefresh {
    Rotated { email: Email, session_id: SessionId },
    /// The token matched a row that was already used. The session is now revoked.
    Reused,
    /// Unknown, expired, revoked or a bad secret.
    Invalid,
}

/// Revokes the session matching the refresh token. Idempotent.
async fn session_revoke(&self, proof: RefreshProof) -> Result<bool, Error>;
/// Looks up an access or personal token. For access tokens, joins the session and
/// rejects a revoked or expired one. Returns the email.
async fn token_authenticate(&self, id: &TokenId, secret_sha256: &[u8; 32]) -> Result<Option<Caller>, Error>;

async fn personal_token_create(&self, token: NewPersonalToken) -> Result<ApiTokenInfo, Error>;
async fn personal_token_list(&self, email: &Email) -> Result<Vec<ApiTokenInfo>, Error>;
async fn personal_token_delete(&self, email: &Email, id: &TokenId) -> Result<bool, Error>;

async fn tenant_create(&self, tenant: NewTenant, owner: &Email, owner_token: Option<NewPersonalToken>) -> Result<TenantCreate, Error>;
async fn tenant_list_for(&self, email: &Email) -> Result<Vec<Tenant>, Error>;
async fn tenant_get_for(&self, email: &Email, id: &TenantId) -> Result<Option<Tenant>, Error>;
```

`tenant_create` inserts the tenant, its owner into `tenant_accounts`, and the optional owner personal token in one transaction. It returns `EmailLimitReached` when open registration's 5-tenant limit is hit. The other depot methods for tokens are in the trait above.

### CLI

- **Credentials** live in `~/.config/mattrax/credentials.json` (mode `0600`), keyed by **server URL**, not by tenant. Each entry holds the account email and either a session's access and refresh tokens with their expiries, or a personal token. The OS keychain can come later. One login works for every tenant on that server.
- **Signing in**: `mttx auth login [--server <url>] [--email <email>]`
  - The server comes from `tenant.server` in `mattrax.yaml` in the current directory or its parents, or `--server`.
  - The email prompt suggests `git config user.email`.
  - After `startLogin`, it prints "Check your email" and asks for the code, re-asking on a wrong code until the attempts run out.
  - On success it stores the session. If `mattrax.yaml` names a tenant, it calls `listTenants` and warns if that tenant isn't in the list.
- **Signing in with a token**: `mttx auth login --token <token>`, or a personal token piped on stdin, checks it with `getSession` and stores it. If stdin isn't a terminal and there's no token, the CLI fails with a message pointing at `--token` and `MTTX_TOKEN` instead of hanging on a prompt.
- **Refreshing**: every request takes the stored access token, refreshing it first when it expires within a minute. A `401` triggers one refresh and one retry. Refresh is serialised with a file lock, and the new pair is written atomically. `refresh-token-reused` clears the stored session and asks the user to log in again.
- **Signing out**: `mttx auth logout` calls `/auth/logout` with the refresh token, so the session is revoked on the server, then removes the server's entry from the credentials file. Personal tokens are only removed locally; revoke them with `mttx token rm`.
- **Status**: `mttx auth status` shows the server, account, token expiry and the tenants the account can access (`getSession` + `listTenants`).
- **Token from the environment**: `MTTX_TOKEN` overrides the stored token, for non-GitHub CI. GitHub Actions uses OIDC automatically when `ACTIONS_ID_TOKEN_REQUEST_URL` is set and no token is configured.
- **`mttx init`**: see [Three entry points, one login](#three-entry-points-one-login). In admin mode it reads `MATTRAX_ADMIN_TOKEN` from the environment when set instead of prompting.
- **Managing personal tokens**: `mttx token create [name] [--expires <duration>]`, `mttx token ls` and `mttx token rm <id>`. These act on the signed-in email, across all its tenants.
## Tenant deletion and purge

Tenant deletion is a soft delete with a 30-day restore window. This keeps restoring simple: the tenant's rows and storage objects stay exactly as they were, no data is moved to a separate place, and restore just clears `deleted_at`.

### Behaviour

- **`DELETE /tenants/{tenant}`** (`deleteTenant`): account token only; sets `deleted_at` and returns `200 Tenant` with `deleted_at` and `restore_by` (30 days later). Returns `404 tenant-not-found` if the tenant is missing, the caller has no access, or it is already deleted.
- **`POST /tenants/{tenant}/restore`** (`restoreTenant`): account token only, checked against the preserved `tenant_accounts`. Returns `200 Tenant` with `deleted_at` cleared. It returns `410 tenant-expired` after the 30-day window or once a purge has started, and `409 not-deleted` if the tenant is already active.
- **`GET /tenants?include_deleted=true`** (`listTenants`): lists the caller's deleted tenants too, with `deleted_at` and `restore_by`, so they can be found for restore. The default listing shows active tenants only.
- **During the window, a deleted tenant behaves as if it doesn't exist on every ordinary endpoint.** `tenant_get_for` only returns active tenants, so `TenantAuth` and every `/tenants/{tenant}/...` handler return `404 tenant-not-found`, the same as a missing tenant or one the account has no access to. There is no separate `tenant-deleted` status to handle everywhere, and it doesn't reveal that a tenant with that id existed. The only exceptions are `restoreTenant` and `listTenants?include_deleted=true`, which deliberately look at deleted rows.
- Existing signed links: filesystem blob routes check the tenant is active and reject deleted tenants. Already-issued S3 presigned URLs can't be revoked, but they expire in at most 15 minutes and are cleaned up by the purge. Multipart complete and all other endpoints reject the deleted tenant.
- **Restore** brings back the tenant exactly as it was: active deployment, pending deployments, secrets, files and `tenant_accounts`. Deleting again starts a fresh 30-day window.
- **Deleting or restoring requires an account token** (a signed-in person or personal token); GitHub OIDC gets `403 account-required`. It is as sensitive as approving a deployment.
- **CLI**: `mttx tenant delete [--tenant <id>] [--yes]` uses `tenant.id` from `mattrax.yaml` or `--tenant`, asks you to type the tenant name unless `--yes`, prints the restore deadline, and leaves `mattrax.yaml` in place in case you restore. `mttx tenant restore <id>` restores it, and `mttx tenant ls --deleted` lists deleted tenants with their restore deadlines.

### Cleanup

A background task in `mattrax serve` runs at startup and then hourly. Every replica runs it; there is no leader election. Coordination is just the `purge_started_at` column: a tenant claimed by one replica is skipped by the others, without leases or heartbeats.

For each run:

1. `tenant_claim_purge(now, limit = 10)` atomically claims due tenants, returning only the ones this replica won.
2. The worker deletes all storage under `tenants/{tenant_id}/` (uploaded files and resolved configs) with `Storage::delete_prefix`. On S3 this lists and batch-deletes objects (and aborts incomplete multipart uploads under the prefix); on the filesystem it removes the directory.
3. `tenant_purge_finish(id)` deletes every depot row for the tenant in one transaction.

Storage is deleted before the database rows. If a replica dies partway, `purge_started_at` goes stale after an hour, and the next run retries the storage delete (deleting missing objects is a no-op) and finishes the database delete. If a purge runs longer than an hour and two replicas work on it briefly, that's harmless: deleting is idempotent, the tenant is already past its restore window, and the database delete is a no-op the second time. Email logins, sessions and personal tokens are email-wide, not tenant-owned, so they are untouched.

Today the only tenant resources are the depot rows and those storage objects. Future per-tenant resources (custom domains from the TODO, device records, webhooks) must either live under the tenant's storage prefix or be deleted in the same purge step. While a tenant is deleted, its routes are dark, so none of its resources are served.

## Deployment lifecycle

- **Versions** are numbered `1, 2, 3...` per tenant and allocated from `tenants.latest_version` inside `deployment_create`. The CLI uses the version everywhere, so `get`, `approve`, `promote` and `export` all take the same identifier.
- **`base`**: when a deployment is created, the server records the active version at that moment as its `base`. This is the "ETag" from the secrets section. Approval only moves `active_version` if it still equals `base`. If someone else changed the active deployment in between, approval fails with `409 stale-base`. The deployment then has to be recreated, or approved with `force: true` after a human has seen the warning.
- **Tenant access follows the active deployment**: approving or promoting a deployment replaces `tenant_accounts` with that deployment's `deployment_accounts`. No extra step is needed to grant or remove access.
- **Status**: `pending` → `approved`. Pending deployments are never discarded. Once the active deployment moves past a pending deployment's `base`, `deployment ls` shows it as stale and it can only be approved with `--force`. `active` is not a status. It is `tenants.active_version == version`, and the API reports it as a boolean.
- **Redeploy** (used by `mttx secret create --redeploy`): create a new pending deployment with an existing deployment's config hash, a fresh secret snapshot and `base` set to the current active version. No client-side resolution is needed, so it also works from a machine without the repository.
## HTTP API

Everything lives under `/api/v1`. The OpenAPI document comes from the `Endpoint` constants in `mttx-api`, as it does for `getHealth` today. The rules:

- **One tag per resource**: `System`, `Auth`, `Tenants`, `Files`, `Deployments`, `Secrets`. Operation ids are unprefixed verbs (`createDeployment`).
- **Every path is tenant-scoped**: `/tenants/{tenant}/...`. A self-hosted server with one tenant uses the same paths, so clients have one code path.
- **Newtypes for every identifier** (in `mttx-domain`), each with a documented format: `TenantId` (`tnt_` + 26-char ULID), `TokenId` (`tok_` + ULID), `LoginId` (`lgn_` + ULID), `DeploymentVersion` (u32 ≥ 1), `SecretName` (`^[a-z0-9][a-z0-9_-]{0,62}$`), `Sha256` (64 lowercase hex), `Timestamp` (RFC 3339 UTC).
- **Errors** use one `Problem` body (`application/problem+json`, RFC 9457): `{ type, title, status, detail, code, issues? }`. `code` is a per-endpoint string enum, so clients match on it and never parse prose. `issues` is `[{ code, pointer, message }]` for 422 responses.
- **List responses** return `{ items, next_cursor }`. Only deployments need a cursor today.
- Every type and field gets a doc comment, which becomes its OpenAPI description.

### Endpoints

| Method & path | operationId | Request | Success | Errors (`code`) |
| --- | --- | --- | --- | --- |
| `GET /health` | `getHealth` | – | `200 Health` | `503` (exists) |
| `POST /auth/login` | `startLogin` (no auth) | `{ email }` | `202 { login_id, expires_at }` (same for every email) | `403 email-login-disabled`, `429 too-many-requests` |
| `POST /auth/login/{login_id}/verify` | `verifyLogin` (no auth) | `{ code }` | `201 NewSession` | `401 wrong-code` (+ `attempts_left`), `410 login-gone` |
| `POST /auth/refresh` | `refreshSession` (refresh token in body) | `{ refresh_token }` | `200 TokenPair` | `401 invalid-refresh-token \| refresh-token-reused` |
| `POST /auth/logout` | `logout` (refresh token in body) | `{ refresh_token }` | `204` | – |
| `GET /auth/session` | `getSession` (account token) | – | `200 { account: Account, token: TokenInfo }` | – |
| `GET /auth/tokens` | `listTokens` (account token) | – | `200 { items: [TokenInfo] }` | – |
| `POST /auth/tokens` | `createToken` (account token) | `{ name, expires_at? }` | `201 NewApiToken` | `422` |
| `DELETE /auth/tokens/{id}` | `deleteToken` (account token) | – | `204` | `404 token-not-found` |
| `GET /tenants` | `listTenants` (account token) | `?include_deleted` | `200 { items: [Tenant] }` (tenants the account can access; deleted only when asked) | – |
| `POST /tenants` | `createTenant` (admin token, or account token in open mode) | `{ name, owner_email? }` | `201 { tenant: Tenant, owner_token?: NewApiToken }` | `401`, `403 registration-disabled \| tenant-limit-reached`, `422` |
| `GET /tenants/{tenant}` | `getTenant` | – | `200 Tenant` | `404 tenant-not-found` |
| `DELETE /tenants/{tenant}` | `deleteTenant` (account token) | – | `200 Tenant` (with `deleted_at`, `restore_by`) | `403 account-required`, `404 tenant-not-found` |
| `POST /tenants/{tenant}/restore` | `restoreTenant` (account token) | – | `200 Tenant` | `403 account-required`, `404 tenant-not-found`, `409 not-deleted`, `410 tenant-expired` |
| `POST /tenants/{tenant}/files/uploads` | `createFileUploads` | `{ files: [{ sha256, size }] }` (≤ 1000) | `200 { uploads: [UploadTarget] }` (missing files only; single or multipart) | `413 file-too-large`, `422` |
| `POST /tenants/{tenant}/files/uploads/{upload_id}/parts` | `createFileUploadParts` | `{ parts: [u32] }` (≤ 1000) | `200 { parts: [{ part_number, url, headers, expires_at }] }` | `403 invalid-upload-token`, `410 upload-expired` |
| `POST /tenants/{tenant}/files/uploads/{upload_id}/complete` | `completeFileUpload` | `{ parts: [{ part_number, etag }] }` | `200 FileInfo` | `403 invalid-upload-token`, `409 upload-incomplete`, `422 hash-mismatch` |
| `DELETE /tenants/{tenant}/files/uploads/{upload_id}` | `abortFileUpload` | – | `204` | `403 invalid-upload-token` |
| `POST /tenants/{tenant}/files/downloads` | `createFileDownloads` | `{ sha256: [Sha256] }` | `200 { downloads: [DownloadTarget] }` | `404 file-not-found` |
| `PUT /blobs/{token}` | `uploadBlob` (signed URL, filesystem storage only) | raw bytes | `204` | `403 invalid-blob-token`, `404 blob-route-disabled`, `422 hash-mismatch` |
| `GET /blobs/{token}` | `downloadBlob` (signed URL, filesystem storage only) | – | `200` raw bytes | `403 invalid-blob-token`, `404 blob-route-disabled` |
| `POST /tenants/{tenant}/deployments` | `createDeployment` | `{ config: ResolvedConfig, message? }` | `201 Deployment` | `422 invalid-config \| missing-secrets \| missing-files` (+ `issues`) |
| `GET /tenants/{tenant}/deployments` | `listDeployments` | `?limit&cursor` | `200 { items: [Deployment], active, next_cursor }` | – |
| `GET /tenants/{tenant}/deployments/{version}` | `getDeployment` | – | `200 DeploymentDetail` | `404 deployment-not-found` |
| `GET /tenants/{tenant}/deployments/{version}/config` | `getDeploymentConfig` | – | `200 ResolvedConfig` | `404` |
| `POST /tenants/{tenant}/deployments/{version}/approve` | `approveDeployment` (account only) | `{ force?: bool }` | `200 Deployment` | `403 approval-requires-account`, `409 not-pending \| stale-base` |
| `POST /tenants/{tenant}/deployments/{version}/promote` | `promoteDeployment` (account only) | – | `200 Deployment` | `403 approval-requires-account`, `409 not-approved` |
| `POST /tenants/{tenant}/deployments/{version}/redeploy` | `redeployDeployment` | `{ message? }` | `201 Deployment` | `422 missing-secrets` |
| `GET /tenants/{tenant}/secrets` | `listSecrets` | – | `200 { items: [SecretInfo] }` | – |
| `PUT /tenants/{tenant}/secrets/{name}` | `putSecret` | `{ value }` | `201` or `200 SecretInfo` | `422 invalid-secret` |
| `DELETE /tenants/{tenant}/secrets/{name}` | `deleteSecret` | – | `204` | `404 secret-not-found` |

Every `/tenants/{tenant}/...` route accepts a Mattrax access or personal token of an account with access, or a GitHub OIDC token allowed by the tenant's CI rules. They can return `401 unauthorized`, `404 tenant-not-found` (missing tenant, an account without access, or a deleted tenant) or `403 github-not-allowed`. Only `restoreTenant` works on a deleted tenant. `/auth/session`, `/auth/tokens` and `GET /tenants` need an account token. `Health` gains `registration: "disabled" | "admin" | "open"` and `login: "email" | "token-only"`.

### Core types

```rust
/// A deployment's place in the approval flow.
enum DeploymentStatus { Pending, Approved }

struct Deployment {
    version: DeploymentVersion,
    status: DeploymentStatus,
    /// Whether this is the deployment devices are being moved to.
    active: bool,
    /// The active version when this deployment was created; approval requires it to still be active.
    base: Option<DeploymentVersion>,
    message: Option<String>,
    created_at: Timestamp,
    created_by: Actor,
    approved_at: Option<Timestamp>,
    approved_by: Option<Actor>,
}

/// Who did something.
#[serde(tag = "kind")]
enum Actor {
    Account { email: Email },
    Github {
        repository: String,
        git_ref: String,
        environment: Option<String>,
        workflow: Option<String>,
        run_id: Option<String>,
        sha: Option<String>,
    },
}

struct DeploymentDetail {
    #[serde(flatten)] deployment: Deployment,
    /// Names of the secrets snapshotted into this deployment.
    secrets: Vec<SecretName>,
    /// Files referenced by this deployment.
    files: Vec<FileInfo>,
}

struct SecretInfo { name: SecretName, created_at: Timestamp, updated_at: Timestamp }
struct FileInfo   { sha256: Sha256, size: u64 }
struct Tenant {
    id: TenantId,
    name: String,
    created_at: Timestamp,
    active_deployment: Option<DeploymentVersion>,
    /// Set while the tenant is deleted.
    deleted_at: Option<Timestamp>,
    /// `deleted_at` + 30 days; the last moment it can be restored.
    restore_by: Option<Timestamp>,
}

struct Account { email: Email }

enum TokenKind { Access, Personal }
struct TokenInfo {
    id: TokenId,
    kind: TokenKind,
    /// Set for personal tokens.
    name: Option<String>,
    expires_at: Timestamp,
    last_used_at: Option<Timestamp>,
}
/// Returned once when a personal token is minted. `token` is never shown again.
struct NewApiToken { #[serde(flatten)] info: TokenInfo, token: String }
struct TokenPair {
    access_token: String,
    refresh_token: String,
    access_expires_at: Timestamp,
    refresh_expires_at: Timestamp,
}
struct NewSession { account: Account, tokens: TokenPair }

struct DownloadTarget { sha256: Sha256, url: String, expires_at: Timestamp }
// UploadTarget: see "Uploads and downloads".
```

`ResolvedConfig` is the `mttx-config` schema type, so the OpenAPI document describes the configuration itself.

## CLI command → API mapping

| Command | Calls |
| --- | --- |
| `mttx init [path]` | `getHealth` → open: email login if needed, then `createTenant { name }`; admin: `createTenant { name, owner_email }` with the admin token. Stores the session or `owner_token`, then writes `mattrax.yaml` |
| `mttx auth login` | Server from `mattrax.yaml` or `--server` → `startLogin { email }` → code → `verifyLogin`; then `listTenants` to check a configured tenant. `--token` → `getSession` |
| `mttx auth logout` | `logout { refresh_token }` |
| `mttx auth status` | `getSession` + `listTenants` |
| `mttx tenant ls [--deleted]` | `listTenants` (+ `include_deleted=true` when `--deleted`) |
| `mttx tenant delete [--tenant <id>] [--yes]` | Tenant from `mattrax.yaml` or `--tenant`; asks the user to type the tenant name unless `--yes`; `deleteTenant`; prints the restore deadline |
| `mttx tenant restore <id>` | `restoreTenant` |
| `mttx token create / ls / rm` | `createToken` / `listTokens` / `deleteToken` (signed-in account; works across tenants) |
| `mttx validate [--offline]` | local resolution + `listSecrets` |
| `mttx deployment create [-m msg] [--jobs N]` | resolve + validate → hash (cached, parallel) → `createFileUploads` → parallel uploads to the targets → `createDeployment` |
| `mttx deployment ls` | `listDeployments` |
| `mttx deployment get <version>` | `getDeployment` |
| `mttx deployment approve [<version>] [--force]` | `approveDeployment`, which needs a signed-in person (defaults to the newest pending deployment, after a confirmation prompt) |
| `mttx deployment promote <version>` | `promoteDeployment` |
| `mttx deployment export [--tenant <id>] <version> <dir>` | `getDeploymentConfig` + `createFileDownloads` + parallel downloads, writes `mattrax.json` with `$file` paths rewritten to `files/<sha256>.<ext>`. The output is valid configuration, so it can be deployed again as is |
| `mttx secret ls` | `listSecrets` |
| `mttx secret create [name] [--redeploy \| --no-redeploy]` | `putSecret`; reads stdin when it is not a TTY and prompts with hidden input otherwise. If the active deployment references the secret, asks whether to `redeployDeployment` it |
| `mttx secret rm [name]` | `deleteSecret`; warns if the active deployment references it (its snapshot keeps working) |

`download` is renamed to `export` to match `mttx policies export`.

## Crate layout

| Crate | Change |
| --- | --- |
| `mttx-config` | Uses `mttx-domain` for `SecretName`/`Sha256`. Spanned parser, `extends`, tag resolution, schema types (`Deserialize + Type`), diagnostics |
| `mttx-domain` (new, `crates/domain`) | Identifier newtypes, records and `Envelope`, shared by config, depot, API and CLI. No I/O |
| `mttx-depot` (+ sqlite/mysql) | Replace the KV methods with domain operations, add per-backend SQL migrations and a conformance suite |
| `mttx-storage` (+ fs/s3) | Add `head`, `put_verified`, `presign`, the multipart methods and `delete_prefix` (S3 presigns and starts multipart uploads; filesystem returns `None`/unsupported) |
| `mttx-api` | Endpoint constants, DTOs, `Problem`. Depends on `mttx-domain`, and on `mttx-config` for `ResolvedConfig` |
| `mttx-api-backend` | One module per tag, plus `crypto.rs` (envelope and HKDF), `blob_token.rs` (signed blob URLs and multipart upload tokens) `auth.rs` (middlewares, token issuing and hashing, session refresh), `oidc.rs` (GitHub JWT verification and CI rule matching), `login.rs` (codes and rate limits), `mail.rs` (an SMTP or log mailer behind one trait) and `purge.rs` (the tenant purge worker). Handlers stay thin. Split out a domain crate only when a second consumer needs one |
| `mttx` (CLI) | Commands use a typed client built from the `mttx-api` endpoints with `ruse-client`, and render diagnostics. A `transfer` module holds the hash cache and the parallel upload/download queue, including multipart parts |
| `apps/mattrax` (server) | Spawns `mttx_api_backend::purge::run` at startup inside the existing runtime |

## Open questions

- **Roles.** Every account can approve. Per-account roles (for example, read-only accounts) could be added to `accounts:` when needed.
- **Abuse controls for open registration.** Is a limit of 5 tenants per email plus rate limits enough for Cloud, or does it also need a captcha or billing step?
