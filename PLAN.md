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

- Set `MATTRAX_SECRET_KEY` to 32 random bytes, base64-encoded. In release builds the server refuses to start without it. Debug builds generate `data/secret.key`.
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
    async fn tenant_create(&self, tenant: NewTenant, token: NewToken) -> Result<TenantCreate, Error>;
    async fn tenant_get(&self, id: &TenantId) -> Result<Option<Tenant>, Error>;

    // Files (the bytes are in storage; this records that a tenant uploaded them)
    async fn file_record(&self, tenant: &TenantId, file: FileInfo) -> Result<(), Error>;
    async fn file_missing(&self, tenant: &TenantId, hashes: &[Sha256]) -> Result<Vec<Sha256>, Error>;

    // API tokens: see "Authentication"
    async fn token_create(&self, tenant: &TenantId, token: NewToken) -> Result<ApiTokenInfo, Error>;
    async fn token_list(&self, tenant: &TenantId) -> Result<Vec<ApiTokenInfo>, Error>;
    async fn token_delete(&self, tenant: &TenantId, id: &TokenId) -> Result<bool, Error>;
    async fn token_authenticate(&self, id: &TokenId, secret_sha256: &[u8; 32]) -> Result<Option<Caller>, Error>;

    // Secrets
    async fn secret_list(&self, tenant: &TenantId) -> Result<Vec<SecretInfo>, Error>;
    async fn secret_put(&self, tenant: &TenantId, name: &SecretName, envelope: &Envelope) -> Result<SecretPut, Error>;
    async fn secret_delete(&self, tenant: &TenantId, name: &SecretName) -> Result<bool, Error>;

    // Deployments
    async fn deployment_create(&self, tenant: &TenantId, deployment: NewDeployment) -> Result<DeploymentCreate, Error>;
    async fn deployment_list(&self, tenant: &TenantId, page: Page) -> Result<DeploymentPage, Error>;
    async fn deployment_get(&self, tenant: &TenantId, version: DeploymentVersion) -> Result<Option<DeploymentDetail>, Error>;
    async fn deployment_secrets(&self, tenant: &TenantId, version: DeploymentVersion) -> Result<Vec<(SecretName, Envelope)>, Error>;
    async fn deployment_approve(&self, tenant: &TenantId, version: DeploymentVersion, force: bool) -> Result<DeploymentApprove, Error>;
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

- **Identifiers and values**: `TenantId`, `TokenId`, `LoginId`, `DeploymentVersion`, `SecretName`, `Sha256`, `Timestamp` and `Email`. Each has a checked constructor (`SecretName::parse`, `Sha256::from_hex`, ...) and implements `FromStr`, `Display`, `Serialize`/`Deserialize` (deserialising checks the value) and `specta::Type` (a documented string or integer). An invalid name is rejected in the same way whether it comes from YAML, a CLI argument, a request body or a database row.
- **Records**: `Tenant`, `Deployment`, `DeploymentDetail`, `DeploymentStatus`, `Actor`, `SecretInfo`, `FileInfo`, `ApiTokenInfo` and `TokenSource`.
- **`Envelope`**: an encrypted secret, as opaque bytes. The crate defines the type; encrypting and decrypting stay in `mttx-api-backend`, which holds the key.

What stays out of the crate:

- **Behaviour and I/O**: no sqlx, HTTP or crypto. The dependencies are only `serde`, `specta`, `ulid` and `time`, so the CLI can use the crate cheaply. Database backends convert columns to these types themselves.
- **Depot inputs and outcomes** (`NewDeployment`, `DeploymentCreate`, `LoginVerify`, ...) stay in `mttx-depot`, because they describe the depot's contract.
- **API request and response bodies** stay in `mttx-api`. Examples are `NewApiToken`, which carries the raw token, and request structs like `{ tenant, email }`. They embed domain types instead of redefining them.

Dependency direction: `mttx-domain` ← `mttx-config`, `mttx-depot`, `mttx-api` ← `mttx-api-backend`, `mttx`. `mttx-depot` and `mttx-api` never depend on each other.

### Schema

```sql
CREATE TABLE tenants (
  id              TEXT PRIMARY KEY,          -- tnt_<ulid>
  name            TEXT NOT NULL,
  latest_version  INTEGER NOT NULL DEFAULT 0, -- last allocated deployment version
  active_version  INTEGER NULL,              -- FK to deployments(tenant_id, version)
  created_at      TEXT NOT NULL
);

CREATE TABLE deployments (
  tenant_id     TEXT NOT NULL REFERENCES tenants(id),
  version       INTEGER NOT NULL,
  base_version  INTEGER NULL,                -- tenants.active_version when created
  status        TEXT NOT NULL CHECK (status IN ('pending', 'approved')),
  config_sha256 TEXT NOT NULL,               -- storage key of the resolved config
  message       TEXT NULL,
  created_at    TEXT NOT NULL,
  approved_at   TEXT NULL,
  PRIMARY KEY (tenant_id, version)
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
  2. Insert the `deployments` row with `base_version = active_version`.
  3. `INSERT INTO deployment_secrets SELECT ... FROM secrets WHERE tenant_id = ? AND name IN (...)`, and do the same for `deployment_files` from `files`.
  4. If fewer rows were copied than names or hashes requested, roll back and return `MissingSecrets`/`MissingFiles` with the difference.

  Nothing is written if a check fails, so version numbers have no gaps. The snapshot and the missing-secret check are the same statement, so a secret deleted mid-request can't slip through.
- **`deployment_approve`**, in one transaction:
  1. `UPDATE deployments SET status = 'approved', approved_at = ? WHERE tenant_id = ? AND version = ? AND status = 'pending'`.
  2. `UPDATE tenants SET active_version = ? WHERE id = ? AND active_version IS ?` (`<=>` on MySQL), with the deployment's `base_version`. The `AND active_version IS ?` condition is dropped when `force` is set.
  3. If either update affects zero rows, roll back and read the row again to work out which outcome to return.
- **`deployment_promote`**: `UPDATE tenants SET active_version = ? WHERE id = ? AND EXISTS (SELECT 1 FROM deployments WHERE ... AND status = 'approved')`.
- **`secret_put`**: an upsert. Comparing the `created_at` that comes back with the current time tells `Created` and `Replaced` apart, or the backend can try an insert and fall back to an update.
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
   - Everything else gets a short-lived upload target.

   A re-run after a failure only sends what didn't finish. A deployment that changes nothing but YAML uploads no files.
5. **Upload in parallel.** Up to `--jobs` uploads run at once (default 8, also `MTTX_UPLOAD_JOBS`):
   - The largest files start first, so one big installer doesn't start last and hold up the finish.
   - Bodies stream from disk with an exact `Content-Length`.
   - Network errors and `5xx` responses are retried three times with exponential backoff and jitter.
   - If targets expire mid-run (a `403` from S3 or the server), the client asks `createFileUploads` once more for the files that are left.
   - Progress is one overall bar plus a line per active file. Ctrl-C stops in-flight uploads and exits without creating a deployment.
6. **Create the deployment.** The resolved config is small and goes inline in `createDeployment`. The server stores it by content hash, so an unchanged config costs nothing. Uploads that went straight to S3 never pass through the server, so before calling `deployment_create`, the server looks up each referenced hash that isn't recorded yet (`Storage::head`) and records the ones that exist. Anything still missing is returned as `422 missing-files`.

### Upload targets

```rust
/// Where and how to upload one file. The client sends exactly this request; it does not build URLs itself.
struct UploadTarget {
    sha256: Sha256,
    /// Always `PUT` today.
    method: UploadMethod,
    url: String,
    /// Headers that must be sent unchanged, because they are covered by the signature.
    headers: BTreeMap<String, String>,
    expires_at: Timestamp,
}
```

The client handles every target the same way, so it doesn't need to know which storage backend the server uses.

- **S3 storage**: presigned S3 `PutObject` URLs, valid for 15 minutes. The signature covers `content-length` and `x-amz-checksum-sha256` (the base64 digest), so S3 itself rejects a body that doesn't match its hash. A content-addressed key can never hold the wrong bytes, and the server never has to read the upload. Files can be up to 5 GiB, the S3 single-PUT limit.
- **Filesystem storage**: the server signs its own URLs, which point at `PUT /api/v1/blobs/{token}`. The token is `base64url(payload).base64url(hmac)`, where the payload is `{ op, tenant, sha256, size, exp }`. The HMAC key is derived from `MATTRAX_SECRET_KEY` with HKDF (`info = "mattrax blob url v1"`), so the encryption key is never used directly. The route checks the token, then streams the body to a temporary file while hashing it, checks the size and hash, and atomically renames the file into its content-addressed key. When storage is S3, the route stays in the OpenAPI document but returns `404 blob-route-disabled`.
- URLs are absolute and built from `MATTRAX_PUBLIC_URL`. When it isn't set, the server builds them from the listen address. Per-tenant domains (see the TODO) will need the same setting.

Downloads for `mttx deployment export` work the same way. `createFileDownloads` returns presigned `GetObject` URLs, or `GET /api/v1/blobs/{token}` for filesystem storage. They run in parallel with the same `--jobs` limit, and files already in the export directory with a matching hash are skipped.

### Storage trait additions

```rust
/// Size of a stored file, or None when it doesn't exist.
async fn head(&self, key: &str) -> Result<Option<FileInfo>, Error>;

/// Stream a body into `key`, failing without writing anything if its size or sha256 don't match.
async fn put_verified(&self, key: &str, body: BoxStream<'_, io::Result<Bytes>>, expect: Expected) -> Result<(), Error>;

/// A presigned request, or None when the backend can't presign (the server then signs its own URL).
fn presign(&self, request: Presign) -> Result<Option<PresignedRequest>, Error>;
```

`Presign` is `Put { key, size, sha256, expires_in }` or `Get { key, expires_in }`. `put_verified` replaces whole-body `put` for uploads, which removes the 512 MiB buffering limit.
## Authentication

Everything a client does goes through an **API token**. There are four ways to get one. Each records *who* the token acts for, so the audit trail and approval rules can tell people apart from CI.

| How | Who it's for | Token is tied to | Lifetime |
| --- | --- | --- | --- |
| Email sign-in (`mttx auth login`) | A person listed under `accounts:` in configuration | That account's email | 30 days |
| `createTenant` (`mttx init`) | Whoever created the tenant | The owner email | 30 days |
| `createToken` (`mttx token create`) | Scripts and CI outside GitHub | The account that created it | Chosen, at most 1 year |
| GitHub Actions OIDC | CI in an allowed repository | `github:<owner>/<repo>@<ref>` | 1 hour |

Creating a tenant has its own rules. See [Registration](#registration-creating-a-tenant).

### Registration (creating a tenant)

`createTenant` is how every tenant is made, on Cloud and self-hosted alike. `MATTRAX_REGISTRATION` controls who may call it:

| `MATTRAX_REGISTRATION` | Who can create a tenant | Typical use |
| --- | --- | --- |
| `disabled` (default) | Nobody | A self-hosted server whose tenant already exists |
| `admin` | Callers with the **admin token** (`MATTRAX_ADMIN_TOKEN`, required in this mode) | Self-hosting. The operator runs `mttx init` once |
| `open` | Anyone who proves they own an email address with an email code | Mattrax Cloud |

- **The admin token** is a server setting, not a concept. It is accepted only by `createTenant` and compared in constant time.
- **Open registration reuses email sign-in.** The CLI calls `startLogin` with no tenant, the server emails a code, and the CLI passes `{ login_id, code }` to `createTenant` instead of an owner email. The verified address becomes the owner. Cloud needs no separate sign-up service or browser handoff. It is the same server with `MATTRAX_REGISTRATION=open`.
- In `open` mode the server refuses to start unless email delivery is configured. That mode also adds a limit of 5 tenants per verified email, on top of the sign-in rate limits.
- `getHealth` reports the mode, so `mttx init` picks the right prompts, or fails before asking anything when the mode is `disabled`.

```rust
/// How the owner of a new tenant is established.
#[serde(tag = "kind")]
enum TenantOwner {
    /// Trusted as given. Requires the admin token.
    Email { email: Email },
    /// Proven by an email code from `startLogin` without a tenant. Requires open registration.
    VerifiedEmail { login_id: LoginId, code: String },
}
```

The handler checks the code with `login_verify` (which consumes it) before `tenant_create`. If `tenant_create` then fails, the user starts again with a new code. That's simpler than doing both in one transaction, and it should be rare.

### Three entry points, one sign-in

| Situation | Command | What happens |
| --- | --- | --- |
| New tenant | `mttx init [path]` | Fails if `mattrax.yaml` exists, suggesting `mttx auth login` instead. Otherwise it asks for Cloud or a server URL, calls `getHealth`, then follows the registration mode: **open** → name, email, code; **admin** → admin token, name, owner email. It calls `createTenant`, stores the returned token, and writes `mattrax.yaml` with `tenant.id`, `tenant.server` (omitted for Cloud) and the owner in `accounts:` |
| Existing configuration, for example a freshly cloned repository | `mttx auth login` | Reads `tenant.server` and `tenant.id` from `mattrax.yaml` in the current directory or its parents, then does email sign-in. No questions about where the tenant lives |
| Existing tenant, no repository | `mttx auth login --server <url> --tenant <id>`, then `mttx deployment export <version> <dir>` | Signs in, then writes out the active configuration, which is a valid starting repository |

All three share one CLI module, `signin`: request a code, prompt with retries on wrong codes, and store the token. Only the final call differs: `verifyLogin` for sign-in, `createTenant` for registration.
### Accounts are configuration

`accounts:` in configuration decides who can sign in. Removing someone is a reviewed, approved change like any other:

```yaml
accounts:
  - name: Oscar Beaumont
    email: oscar@acme.example
```

- Sign-in checks the email against the accounts in the **active** deployment. Matching is case-insensitive.
- Every request made with an account-bound token checks that the account is still in the active deployment. The server keeps each tenant's set of account emails in memory and refreshes it when the active deployment changes. When a deployment that removes someone becomes active, their tokens stop working at once. Nobody has to hunt down and revoke them.
- **Bootstrap:** a new tenant has no active deployment, so it has no accounts yet. Until the first deployment is approved, the tenant's owner email (given by the admin, or verified during open registration) counts as the only account. After that, configuration is the only source of accounts. `mttx init` writes the owner into the template's `accounts:` so the first deployment keeps them.

### Email sign-in

Sign-in happens entirely in the terminal: no browser, no redirect. It works over SSH, and an agent can relay the code from a human. The server emails a one-time code and the CLI exchanges it for a token.

```
mttx                                   server                                mail
 │ POST /auth/login {tenant, email}  ──▶ account in active config?
 │                                       yes → store HMAC(code), send ──────▶ "Your code is 482 913"
 │ ◀── 202 {login_id, expires_at}        no  → send nothing, same response
 │ (prompt for code)
 │ POST /auth/login/{login_id}/verify {code, token_name} ──▶ check, consume
 │ ◀── 201 NewApiToken
```

- **Codes**: six digits, valid for 10 minutes, one use. Only `HMAC(server key, login_id ‖ code)` is stored, with the HMAC key derived from `MATTRAX_SECRET_KEY` by HKDF.
- **Attempt limit**: five wrong codes consume the login, so guessing a six-digit code has odds of 5 in 1,000,000 per email sent. The wrong-code error reports how many attempts are left.
- **`tenant` is optional.** With a tenant, the code signs in to it. Without one, the code proves ownership of the address for open registration, and `startLogin` returns `403 registration-disabled` unless registration is open.
- **No account enumeration**: `startLogin` returns the same `202` whether or not the tenant or account exists, and takes about the same time either way, because the email is sent in the background.
- **Rate limits**: at most 5 emails per address per hour and 20 `startLogin` calls per client IP per hour. Excess calls get `429 too-many-requests` with `Retry-After`. Counters live in memory, which is enough for one server process.
- **Email delivery**: set `MATTRAX_SMTP_URL` (`smtps://user:pass@host:465`) and `MATTRAX_EMAIL_FROM`. `MATTRAX_SMTP_URL=log:` writes the email to the server log instead, which is for local development. Without either setting, email sign-in is off: `startLogin` returns `403 email-login-disabled` and `getHealth` reports `login: "token-only"`, so people use `mttx auth login --token` with a token from `mttx token create` or `mttx init`. Open registration requires email, so this only happens on self-hosted servers.
- A browser-based device flow (RFC 8628) can be added beside this when SSO providers arrive (see the TODO about federation), because SSO needs a browser redirect. The endpoints above don't change when it does.

### API tokens

- **Format**: `mttx_<token id>_<secret>`. The secret is 32 random bytes in base32. The `mttx_` prefix lets GitHub secret scanning and similar tools recognise leaked tokens. The id finds the row and the secret is compared against `sha256(secret)`. A slow password hash isn't needed, because the secret has full entropy.
- The raw token is returned once and never stored.
- **Revoked** by deleting the row, through `deleteToken`, or `deleteSession` for the calling token. Expired tokens are rejected and cleaned up lazily.
- **Tracking**: `last_used_at` is updated at most once a minute per token, so authentication doesn't write to the database on every request.
- **Tenant checks**: a request whose path names a different tenant from the token's returns `404 tenant-not-found`, not `403`, so a token can't be used to probe which tenants exist.

### What a token may do

Every token can read and can create deployments and secrets. **Only tokens tied to an account can approve or promote**, so CI can stage a change but a person has to put it live, in keeping with "humans stay in control". GitHub tokens get `403 approval-requires-account` from `approveDeployment` and `promoteDeployment`. Deployments record `created_by` and `approved_by` as an `Actor`, which is either an account email or a GitHub identity, so `mttx deployment get` shows who did what.

### GitHub Actions (OIDC)

`exchangeGitHubToken` takes `{ tenant, id_token }`, where `id_token` is a GitHub Actions OIDC token whose audience is the server's public URL. The server:

1. checks the token's signature against GitHub's JWKS (cached), along with `iss`, `aud` and `exp`;
2. compares `repository` and `ref` with the rules in the **active deployment's** configuration:

   ```yaml
   tenant:
     ci:
       github:
         - repository: acme/mdm
           ref: refs/heads/main   # optional; any ref when omitted
   ```

3. issues a one-hour API token.

Because the trust rules are configuration, changing them goes through review and approval like any other change. The first deployment, the one that adds these rules, has to be made by a person. The CLI exchanges a token automatically when `ACTIONS_ID_TOKEN_REQUEST_URL` is set and no other token is configured.

### Middleware

Two ruse security middlewares:

- `AdminAuth` (`security::Bearer<AdminToken>`) on `createTenant`. It is optional on that endpoint: with no `Authorization` header, the handler requires a `VerifiedEmail` owner and open registration.
- `TenantAuth` (`security::Bearer<ApiToken>`) on every tenant route and `/auth/session`. It checks the token, its expiry and, for account tokens, that the account is still active. It provides `Caller { tenant: TenantId, token: TokenId, actor: Actor }` to handlers.

Both document their scheme in OpenAPI. Both return the same `401 unauthorized` problem, with a `WWW-Authenticate: Bearer` header, for any rejected credential (missing, malformed, unknown, expired, or a removed account), so the response doesn't reveal which of those it was.

### Depot additions

```sql
ALTER TABLE tenants ADD COLUMN owner_email TEXT NOT NULL;  -- bootstrap account, see above

CREATE TABLE api_tokens (
  tenant_id     TEXT NOT NULL REFERENCES tenants(id),
  id            TEXT PRIMARY KEY,   -- tok_<ulid>
  name          TEXT NOT NULL,      -- e.g. "mttx on oscar-mbp"
  source        TEXT NOT NULL CHECK (source IN ('tenant-created', 'email-login', 'user', 'github-oidc')),
  actor         TEXT NOT NULL,      -- account email, or github:<owner>/<repo>@<ref>
  secret_sha256 BLOB NOT NULL,
  created_at    TEXT NOT NULL,
  expires_at    TEXT NOT NULL,
  last_used_at  TEXT NULL
);

CREATE TABLE logins (
  id         TEXT PRIMARY KEY,      -- lgn_<ulid>
  tenant_id  TEXT NULL REFERENCES tenants(id),  -- NULL: proving an email for open registration
  email      TEXT NOT NULL,
  code_hmac  BLOB NOT NULL,
  attempts   INTEGER NOT NULL DEFAULT 0,
  created_at TEXT NOT NULL,
  expires_at TEXT NOT NULL,
  used_at    TEXT NULL
);

ALTER TABLE deployments ADD COLUMN created_by  TEXT NOT NULL;
ALTER TABLE deployments ADD COLUMN approved_by TEXT NULL;
```

(These go into the initial migration. They're written as `ALTER`s here only to show what's new.)

```rust
async fn login_create(&self, login: NewLogin) -> Result<LoginId, Error>;
/// Checks the code and consumes the login in one transaction:
/// `UPDATE logins SET used_at = ? WHERE id = ? AND used_at IS NULL AND expires_at > ? AND attempts < 5 AND code_hmac = ?`,
/// and on a miss, increments `attempts` instead.
async fn login_verify(&self, id: &LoginId, code_hmac: &[u8; 32]) -> Result<LoginVerify, Error>;

pub enum LoginVerify {
    Verified { tenant: Option<TenantId>, email: Email },
    WrongCode { attempts_left: u8 },
    /// Expired, already used, out of attempts or unknown. These are deliberately indistinguishable.
    Gone,
}
```

`tenant_create` inserts the tenant and its first token in one transaction. The token methods are listed in the depot trait above. `token_authenticate` returns the `Caller`, including its `Actor`.

### CLI

- **Signing in**: `mttx auth login [--server <url>] [--tenant <id>] [--email <email>]`
  - The server and tenant come from `mattrax.yaml` in the current directory or its parents, otherwise the CLI asks.
  - The email prompt suggests `git config user.email`.
  - After `startLogin`, it prints "Check your email" and asks for the code, re-asking on a wrong code until the attempts run out.
  - The token is named `mttx on <hostname>` and stored in `~/.config/mattrax/credentials.json` (mode `0600`), keyed by server URL and tenant, so you can be signed in to several tenants at once. The OS keychain can come later.
- **Signing in with a token**: `mttx auth login --token <token>`, or a token piped on stdin, checks it with `getSession` (which also tells the CLI which tenant the token belongs to) and stores it. If stdin isn't a terminal and there's no token, the CLI fails with a message pointing at `--token` and `MTTX_TOKEN` instead of hanging on a prompt.
- **Signing out**: `mttx auth logout` calls `deleteSession` so the token stops working on the server too, then removes it locally.
- **Status**: `mttx auth status` shows the server, tenant, actor and token expiry from `getSession`.
- **Token from the environment**: `MTTX_TOKEN` overrides the stored token, for CI systems other than GitHub.
- **`mttx init`**: see [Three entry points, one sign-in](#three-entry-points-one-sign-in). With an admin server it reads `MATTRAX_ADMIN_TOKEN` from the environment when set, instead of prompting.
- **Managing tokens**: `mttx token create [name] [--expires <duration>]`, `mttx token ls` and `mttx token rm <id>`.
## Deployment lifecycle

- **Versions** are numbered `1, 2, 3...` per tenant and allocated from `tenants.latest_version` inside `deployment_create`. The CLI uses the version everywhere, so `get`, `approve`, `promote` and `export` all take the same identifier.
- **`base`**: when a deployment is created, the server records the active version at that moment as its `base`. This is the "ETag" from the secrets section. Approval only moves `active_version` if it still equals `base`. If someone else changed the active deployment in between, approval fails with `409 stale-base`. The deployment then has to be recreated, or approved with `force: true` after a human has seen the warning.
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
| `POST /tenants` | `createTenant` (admin token, or none with open registration) | `{ name, owner: TenantOwner }` | `201 { tenant: Tenant, token: NewApiToken }` | `401`, `401 wrong-code` (+ `attempts_left`), `410 login-gone`, `403 registration-disabled \| tenant-limit-reached`, `422` |
| `POST /auth/login` | `startLogin` (no auth) | `{ tenant?, email }` | `202 { login_id, expires_at }` (same response whether or not the account exists) | `403 email-login-disabled \| registration-disabled`, `429 too-many-requests` |
| `POST /auth/login/{login_id}/verify` | `verifyLogin` (no auth) | `{ code, token_name? }` | `201 NewApiToken` | `401 wrong-code` (+ `attempts_left`), `410 login-gone` |
| `GET /auth/session` | `getSession` | – | `200 { tenant: Tenant, token: ApiTokenInfo }` | – |
| `DELETE /auth/session` | `deleteSession` | – | `204` (revokes the calling token) | – |
| `POST /auth/github` | `exchangeGitHubToken` (no auth) | `{ tenant, id_token }` | `201 NewApiToken` | `401 invalid-id-token`, `403 repository-not-allowed` |
| `GET /tenants/{tenant}/tokens` | `listTokens` | – | `200 { items: [ApiTokenInfo] }` | – |
| `POST /tenants/{tenant}/tokens` | `createToken` | `{ name, expires_at? }` | `201 NewApiToken` | `422` |
| `DELETE /tenants/{tenant}/tokens/{id}` | `deleteToken` | – | `204` | `404 token-not-found` |
| `GET /tenants/{tenant}` | `getTenant` | – | `200 Tenant` | `404 tenant-not-found` |
| `POST /tenants/{tenant}/files/uploads` | `createFileUploads` | `{ files: [{ sha256, size }] }` (≤ 1000) | `200 { uploads: [UploadTarget] }` (missing files only) | `413 file-too-large`, `422` |
| `POST /tenants/{tenant}/files/downloads` | `createFileDownloads` | `{ sha256: [Sha256] }` | `200 { downloads: [DownloadTarget] }` | `404 file-not-found` |
| `PUT /blobs/{token}` | `uploadBlob` (signed URL, filesystem storage only) | raw bytes | `204` | `403 invalid-blob-token`, `404 blob-route-disabled`, `422 hash-mismatch` |
| `GET /blobs/{token}` | `downloadBlob` (signed URL, filesystem storage only) | – | `200` raw bytes | `403 invalid-blob-token`, `404 blob-route-disabled` |
| `POST /tenants/{tenant}/deployments` | `createDeployment` | `{ config: ResolvedConfig, message? }` | `201 Deployment` | `422 invalid-config \| missing-secrets \| missing-files` (+ `issues`) |
| `GET /tenants/{tenant}/deployments` | `listDeployments` | `?limit&cursor` | `200 { items: [Deployment], active, next_cursor }` | – |
| `GET /tenants/{tenant}/deployments/{version}` | `getDeployment` | – | `200 DeploymentDetail` | `404 deployment-not-found` |
| `GET /tenants/{tenant}/deployments/{version}/config` | `getDeploymentConfig` | – | `200 ResolvedConfig` | `404` |
| `POST /tenants/{tenant}/deployments/{version}/approve` | `approveDeployment` (account tokens only) | `{ force?: bool }` | `200 Deployment` | `403 approval-requires-account`, `409 not-pending \| stale-base` |
| `POST /tenants/{tenant}/deployments/{version}/promote` | `promoteDeployment` (account tokens only) | – | `200 Deployment` | `403 approval-requires-account`, `409 not-approved` |
| `POST /tenants/{tenant}/deployments/{version}/redeploy` | `redeployDeployment` | `{ message? }` | `201 Deployment` | `422 missing-secrets` |
| `GET /tenants/{tenant}/secrets` | `listSecrets` | – | `200 { items: [SecretInfo] }` | – |
| `PUT /tenants/{tenant}/secrets/{name}` | `putSecret` | `{ value }` | `201` or `200 SecretInfo` | `422 invalid-secret` |
| `DELETE /tenants/{tenant}/secrets/{name}` | `deleteSecret` | – | `204` | `404 secret-not-found` |

Every tenant route (`/tenants/{tenant}/...` and `/auth/session`) can also return `401 unauthorized` or `404 tenant-not-found`. `Health` gains `registration: "disabled" | "admin" | "open"` and `login: "email" | "token-only"`.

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
    Account { email: String },
    Github { repository: String, git_ref: String },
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
struct Tenant     { id: TenantId, name: String, created_at: Timestamp, active_deployment: Option<DeploymentVersion> }

enum TokenSource { TenantCreated, EmailLogin, User, GithubOidc }
struct ApiTokenInfo { id: TokenId, name: String, source: TokenSource, actor: Actor, created_at: Timestamp, expires_at: Timestamp, last_used_at: Option<Timestamp> }
/// Returned once when a token is minted. `token` is never shown again.
struct NewApiToken  { #[serde(flatten)] info: ApiTokenInfo, token: String }

struct DownloadTarget { sha256: Sha256, url: String, expires_at: Timestamp }
// UploadTarget: see "Uploads and downloads".
```

`ResolvedConfig` is the `mttx-config` schema type, so the OpenAPI document describes the configuration itself.

## CLI command → API mapping

| Command | Calls |
| --- | --- |
| `mttx init [path]` | `getHealth` → open: `startLogin` (no tenant) → code → `createTenant`; admin: `createTenant` with the admin token. Then stores the token and writes `mattrax.yaml` |
| `mttx auth login` | Server and tenant from `mattrax.yaml` (or `--server`/`--tenant`) → `startLogin` → code → `verifyLogin`; or `--token` → `getSession` |
| `mttx auth logout` | `deleteSession` |
| `mttx auth status` | `getSession` |
| `mttx token create / ls / rm` | `createToken` / `listTokens` / `deleteToken` |
| `mttx validate [--offline]` | local resolution + `listSecrets` |
| `mttx deployment create [-m msg] [--jobs N]` | resolve + validate → hash (cached, parallel) → `createFileUploads` → parallel uploads to the targets → `createDeployment` |
| `mttx deployment ls` | `listDeployments` |
| `mttx deployment get <version>` | `getDeployment` |
| `mttx deployment approve [<version>] [--force]` | `approveDeployment`, which needs a signed-in person (defaults to the newest pending deployment, after a confirmation prompt) |
| `mttx deployment promote <version>` | `promoteDeployment` |
| `mttx deployment export <version> <dir>` | `getDeploymentConfig` + `createFileDownloads` + parallel downloads, writes `mattrax.json` with `$file` paths rewritten to `files/<sha256>.<ext>`. The output is valid configuration, so it can be deployed again as is |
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
| `mttx-storage` (+ fs/s3) | Add `head`, `put_verified` and `presign` (S3 presigns; filesystem returns `None`) |
| `mttx-api` | Endpoint constants, DTOs, `Problem`. Depends on `mttx-domain`, and on `mttx-config` for `ResolvedConfig` |
| `mttx-api-backend` | One module per tag, plus `crypto.rs` (envelope and HKDF), `blob_token.rs` (signed blob URLs) `auth.rs` (the two security middlewares, the account cache and the GitHub JWKS cache), `login.rs` (codes and rate limits) and `mail.rs` (an SMTP or log mailer behind one trait). Handlers stay thin. Split out a domain crate only when a second consumer needs one |
| `mttx` (CLI) | Commands use a typed client built from the `mttx-api` endpoints with `ruse-client`, and render diagnostics. A `transfer` module holds the hash cache and the parallel upload/download queue |

## Open questions

- **Abuse controls for open registration.** Is a per-email tenant limit plus rate limits enough for Cloud, or does it also need a captcha or billing step?
- **Finding your tenant ids.** Signing in without a repository needs the tenant id. A later `listMyTenants` could follow an email code that has no tenant.
- **Roles.** Every account can currently approve. Per-account roles (for example, read-only accounts) would be added to `accounts:` when needed.
- **Checksum support across S3-compatible providers.** Confirm that `rusty-s3` can sign `x-amz-checksum-sha256`, and that R2 and MinIO enforce it. If a provider doesn't, add `MATTRAX_DIRECT_UPLOADS=false` to route its uploads through `uploadBlob`, where the server checks the hash itself.
- **Files over 5 GiB.** These need presigned multipart uploads, which add create and complete calls.
