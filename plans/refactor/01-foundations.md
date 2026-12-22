# 01. Server foundations

Depends on: nothing. Every other server part builds on this one.

## 1. `MATTRAX_PUBLIC_URL` is required

- `mattrax serve` refuses to start without it in release builds (debug default: §1a). Three fallbacks go:
  - the Host-header fallback in `ApiState::base_url` (`state.rs:308-319`, 16 callers);
  - `configured_base` defaulting to `http://localhost:9005` (`oauth.rs:406`);
  - the localhost default in `MdmConfig.server_url` (`state.rs:57-66`).
- One parsed origin is used everywhere: SSO redirects and SAML SP metadata, DPoP `htu`, the Mattrax SSO `client_id`, the default token-provider audience, MDM URLs, link-flow URLs and file URLs.
- Mattrax Cloud uses `https://manage.mattrax.app`. Fix `CLOUD_URL` in `crates/client/src/client.rs:31`, which is `https://api.mattrax.app` today.

## 1a. Server settings: environment variables only

Server settings have exactly one source: environment variables. There is no server config file, and `mattrax serve` takes no setting arguments. `dotenvy` stays: a `.env` file in the working directory or a parent is loaded into the environment first, and variables already set win (`apps/mattrax/src/main.rs:23-33`, unchanged). Tenant configuration (`mattrax.yaml`) is separate. It is one tenant's desired state, deployed through the API, and never holds server settings.

**Removed second sources**

- The `serve` arguments `--data-dir`, `--listen` and the positional `<storage-url>` (`commands/serve.rs:300-375`).
- The `MATTRAX_BUCKET_URL` alias for `MATTRAX_STORAGE_URL`.

**Every server setting after the refactor**

| Variable | Default | Notes |
|---|---|---|
| `MATTRAX_PUBLIC_URL` | Debug: `http://localhost:9005`. Release: required. | §1 |
| `MATTRAX_LISTEN_ADDR` | `0.0.0.0:9005` | |
| `MATTRAX_DATA_DIR` | Debug: `<crate>/data`. Release: `/opt/mattrax`. | Holds the development secret key and the local defaults below. |
| `MATTRAX_DATABASE_URL` | `sqlite://<data-dir>/mattrax.db` | `sqlite://` or `mysql://` |
| `MATTRAX_STORAGE_URL` | `fs://<data-dir>/storage` | `s3://`, `http(s)://` or `fs://` |
| `MATTRAX_SECRET_KEY` | Debug: generated at `<data-dir>/secret.key`. Release: required. | Base64 of 32 bytes, or `@/path` (`crypto.rs:91-93`). |
| `MATTRAX_RESTART_STATE_DIR` | `<data-dir>/run` | |
| `MATTRAX_SERVICES_URL` | `https://mattrax.app` | `off` disables Cloud Services (part 06). |
| `MATTRAX_APNS_URL` | Apple production | Testing only. |
| `MATTRAX_CLOUD_PLATFORM_KEY` | unset | Turns on cloud mode (part 06). |
| `MATTRAX_SSO_*` | Mattrax SSO when Cloud Services is on | The server provider (part 02). |
| `MATTRAX_LOGIN_CLAIM` | Required outside cloud mode | Part 02. |
| `AWS_*`, `OTEL_*`, `RUST_LOG` | | Standard variables, read by their libraries. |

Every value is a flat string. For `MATTRAX_SSO_SAML_METADATA`, `MATTRAX_SECRET_KEY` and `MATTRAX_SSO_OIDC_CLIENT_SECRET`, `@/path` reads the value from a file, so systemd credentials and Docker or Kubernetes secrets can be mounted as files.

**How each environment sets them**

- **Mattrax Cloud:** a systemd `EnvironmentFile` (`/etc/mattrax/mattrax.env`).
- **Docker:** `-e` or `--env-file`.
- **Development:** debug-build defaults need nothing set to boot. Anything else (`MATTRAX_LOGIN_CLAIM`, S3) goes in `.env`, copied from `.env.example`, which gains `MATTRAX_LOGIN_CLAIM` and the optional `MATTRAX_SSO_*` lines.

## 2. Client IP is removed

Once its callers are gone, nothing needs the client IP:

- the SSO provider listing, email, passkey and user-code rate limits (`sso.rs:466`, `auth_ui.rs:321-743`);
- OAuth register (`oauth.rs:1361`).

Changes:

- Delete `client_ip` (`auth.rs:21-30`).
- The Cloud-only analytics proxy keeps passing `X-Forwarded-For` through to PostHog unchanged (`analytics.rs:25-30`). It never trusted it.
- No `MATTRAX_CLIENT_IP_HEADER`, no `ruse-hyper` change and no CloudFront policy change. If audit records need an IP later, it gets added then.

## 3. `ephemeral_values`

```sql
CREATE TABLE ephemeral_values (
  kind       TEXT NOT NULL,
  "key"      TEXT NOT NULL,
  value      BLOB NULL,      -- encrypted JSON when present
  expires_at TEXT NOT NULL,
  PRIMARY KEY (kind, "key")
);
CREATE INDEX ephemeral_values_expires ON ephemeral_values (expires_at);
```

**Depot operations:**

| Operation | Behaviour |
|---|---|
| `ephemeral_insert(kind, key, value, expires_at)` | Inserts if absent. An expired row counts as absent. Returns whether it inserted. |
| `ephemeral_get(kind, key)` | Returns the row unless it has expired. |
| `ephemeral_update(kind, key, expected_value_sha256, new_value)` | Compare-and-swap. Used for approval state changes. |
| `ephemeral_take(kind, key)` | Atomic delete that returns the value. |
| `ephemeral_purge(now)` | Deletes expired rows. |

**Kinds:**

| Kind | Owner | Used for |
|---|---|---|
| `approval` | 02 | CLI and Android approvals |
| `saml-assertion` | 02 | Replay markers |
| `scep-challenge` | 05 | Single-use markers |
| `session-refresh` | 02 | Claims an OIDC refresh for one session (30 seconds) |

## 4. Resolved configuration cache

Access rules are evaluated on every request (part 03). Today every request does a storage GET and decrypts the secret map (`sso.rs:231-314`, `auth.rs:330-350`).

- Add an in-memory LRU of resolved configurations, keyed by `(tenant_id, config_sha)`.
- Configurations are content-addressed and immutable, so a cache entry never goes stale. The request reads `active_version` from the depot, so it always picks the right key.
- This part ships the generic cache, which holds the resolved configuration with secrets resolved.
- Parts 02 and 03 add their compiled forms to the cached entry: providers with identity keys, and compiled access.

## 5. Leases and cleanup

- **`purge::run`** runs these:
  - `ephemeral_purge`;
  - the session purge (part 02): revoked sessions, and sessions with `claims_checked_at` older than 90 days. No session cleanup exists today.
- **Run-once periodic work** takes a lease that is never released: `depot.lease_acquire(name, holder, now, now + period)`, through a non-releasing variant of `LeaseGuard`. Today's `Drop` releases the lease (`lease.rs:67-78`), which would let another replica run again at once. The lease expiring is what lets the next run happen, so the lease row is the last-run marker. Today the only user is the heartbeat (part 06).
- **`services::run`** runs every 5 seconds on every replica without a lease (`services.rs:1039-1057`). Part 06 deletes it.

## 6. Deleted here

- The in-memory `RateLimiter` (`login.rs:10-11`), together with every caller. None survive (§2). No `rate_limits` table is added. Volumetric protection belongs to the reverse proxy, as documented in `docs/self-hosting.md`.
- `expiring.rs` (`ExpiringMap`). Its users are passkey challenges, SAML replay and the CIMD cache, which are removed or moved. The discovery, JWKS and metadata caches in `oidc.rs` are plain `RwLock` maps that rebuild themselves.

## 7. Testkit

Almost every integration test depends on `crates/testkit`. This part ships the pieces that don't depend on later parts:

- **Fake OIDC issuer.** Generalise `crates/testkit/src/github.rs` into a fake OIDC issuer that serves discovery and a JWKS and mints ID tokens, refresh tokens and CI tokens with any claims. Use it for sign-in tests and token-provider tests, replacing the fakes in `tests/oidc_sso.rs`.
- **Fake SAML IdP.** Serves metadata and signs assertions.
- **Listening mode.** Binds `127.0.0.1:0` and uses `http://127.0.0.1:<port>` as the public URL, for CLI tests.
- **DPoP proof helper** (ES256).

Later parts extend it as they land:

- **02:** `TestServerBuilder` gets a server provider (the fake issuer) and a login claim. It adds a `sign_in(identity)` helper that runs the real SSO callback and replaces `token_for`/`sso_token_for`/`issue_token` (`server.rs:291-343`).
- **03:** `config_json` (`admin.rs:21-27`) emits `tenant.access` instead of `accounts`.
- **04 and 06:** remove `MailBox`, `Registration`, `ses_url`/`configure_ses`, and the `tenant_accounts` setup in `tenant_named`.

Each part keeps the test suite green when it lands.

## 8. Determinism seams

Part 13 runs the whole system in one process from a seed, which needs every source of time, randomness, outbound I/O and background work to be injectable. These are small changes, and they also make the code easier to reason about.

| Seam | Today | After |
|---|---|---|
| **Clock** | `domain::Clock` exists and `ApiState::now` uses it (`state.rs:294`), but a few sites bypass it: `sso.rs:905` (`SystemTime::now`), `mail.rs:256,269` (deleted in 06). | Every time read goes through an injected `Clock`. Lease expiry is decided by the depot from `Clock` time. `lease.rs:51-58` only waits, with `tokio::time`. In `crates/sim` the `Clock` reads the paused tokio clock, so the two are one clock (part 13). The device stream keep-alive (`management/device.rs:443-504`) also only waits. `domain::now()` (`domain/src/lib.rs:492`) is removed in favour of the injected clock. |
| **Entropy** | Randomness comes from `rand::rng()` directly (`crypto.rs:384`, plus helpers in `crypto.rs`, `services.rs`, `sso.rs`, `oauth.rs` and `apple_device/enrollment.rs`). | One `Entropy` trait in `mttx-domain` (`fill_bytes`, plus an `RngCore` adapter for key generation), held by `ApiState` and used by every ID, secret, nonce, PKCE state ID and key generation. Production uses the OS RNG. `crates/sim` uses a seeded ChaCha. |
| **IDs** | Every typed ID comes from `Ulid::generate()` in the ID macro (`domain/src/lib.rs:82`), which reads the wall clock and the OS RNG. Callers include `api-backend` (`lib.rs:107`, `oauth.rs:921,1315,1448`, `apple_device/mdm.rs:110,715`, `apple_device/mod.rs:113`), `android-dm-protocol/src/lib.rs:401`, `android-dm-declarations/src/lib.rs:62` and the testkit. | The ID macro's constructor takes `&dyn Clock` and `&dyn Entropy` and builds the ULID from them. `ApiState::new_id::<T>()` is the usual entry point. |
| **Outbound HTTP** | Several `reqwest::Client`s (`sso.rs`, `oidc.rs`, `apple_push.rs`, `oauth.rs`, `analytics.rs`). | One `Egress` on `ApiState`, with two policies: `safe`, which is the `SafeResolver` client (part 02), and `trusted`, for the env server provider, Cloud Services and APNs. Production wraps reqwest. `crates/sim` routes by host to in-process fakes and refuses everything else. `services-sdk` takes the same client. |
| **Files** | `mttx-client` and `apps/mttx` read and write `credentials.json`, `mattrax.yaml`, `AGENTS.md` and `<config>.pending` with `std::fs`. | One `Files` trait (read, atomic write, remove) passed into `mttx-client`. Production uses the filesystem, and `crates/sim` gives each CLI actor an in-memory one, which also holds its credential store. |
| **Background work** | `tokio::spawn` after a response (`handlers_deployments.rs:656,767`, `android_admin.rs:600,687`, `apple_device/mdm.rs:273,321`), plus the timer loops for purge and the heartbeat. | Every periodic job is a plain `run_once(&ApiState)` (`purge::run_once`, `heartbeat::run_once`, `sweep::run_once` from part 14), with the timer loop as a thin wrapper, so `crates/sim` runs them as actions. Work spawned after a response goes through one `ApiState::spawn` that `crates/sim` can drain at a step boundary, instead of bare `tokio::spawn`. |

**Every crate linked into `crates/sim` takes the seams, not only `api-backend`:**

- `scep` (`lib.rs:350`, `rand::rng`);
- `apple-certs` (`key.rs:80,107`, `cms.rs:646`, `getrandom`);
- `android-dm-protocol` and `android-dm-declarations` (ID generation);
- `services-sdk` (`signing.rs:663`, `SystemTime::now`; `signing.rs:11`, `getrandom`; and its HTTP client is the `Egress`);
- `sql` (`mysql.rs:343`, `SystemTime::now`), which also gains a same-thread SQLite mode for `crates/sim`: `rusqlite` inline on the calling task instead of on a worker thread, with today's single in-memory connection;
- `storage-fs` isn't linked: `crates/sim` uses an in-memory `Storage`;
- `mttx-client` (DPoP keys, and `Files` for every file it touches);
- `crates/testkit` (device keys from `p256` `generate`, IDs, and `github.rs:100` `SystemTime::now`).

They take `&dyn Clock` and `&dyn Entropy` (or `RngCore`) as parameters.

`android-dm-engine`'s shell (its runtime, rustls transport and store) is device-side and not part of the simulated world, so it keeps its own runtime and transport. Its `Agent` machine (part 14) is pure and takes `Cx` like every other machine, so the sim runs it.

### Lints that enforce the seams

All of this is in the workspace `clippy.toml` and `[workspace.lints.clippy]`, so it applies to every crate. CI runs `cargo clippy --workspace --all-targets -- -D warnings`.

**`[workspace.lints.clippy]`**

```toml
disallowed_methods = "deny"
disallowed_types = "deny"
disallowed_macros = "deny"
await_holding_lock = "deny"          # std/parking_lot guard held across .await
await_holding_refcell_ref = "deny"
await_holding_invalid_type = "deny"  # uses `await-holding-invalid-types` below
let_underscore_future = "deny"       # a dropped future silently never runs
unused_async = "warn"
```

**`disallowed-methods`.** Each entry carries a `reason` that names the replacement, so the error tells you what to use:

| Banned | Why | Use instead |
|---|---|---|
| `std::time::SystemTime::now`, `time::OffsetDateTime::now_utc`, `time::OffsetDateTime::now_local`, `chrono::Utc::now`, `chrono::Local::now` | Wall-clock reads that the test clock can't control | The injected `Clock` |
| `std::time::Instant::now`, `std::thread::sleep` | Monotonic time and sleeps that a paused tokio runtime can't advance | `tokio::time::Instant::now`, `tokio::time::sleep` |
| `rand::rng`, `rand::random`, `rand::random_iter`, `rand::random_range`, `getrandom::fill` (paths for the locked `rand` 0.10 and `getrandom` 0.4) | Randomness that can't be seeded | `Entropy` |
| `ulid::Ulid::generate`, `ulid::Ulid::new` | IDs built from the wall clock and the OS RNG | The typed-ID constructor, which takes `&dyn Clock` and `&dyn Entropy` |
| `std::thread::spawn`, `std::thread::Builder::spawn`, `tokio::task::spawn_blocking`, `tokio::task::block_in_place`, `tokio::runtime::Builder::new_multi_thread`, `tokio::runtime::Runtime::new`, `futures::executor::block_on` | Work off the trial's single thread, or a second runtime, whose order can't be replayed | `ApiState::spawn`, async code on the caller's runtime |
| `tokio::spawn`, `tokio::task::spawn` | Background work the test world can't drain at a step boundary | `ApiState::spawn` |
| `reqwest::Client::new`, `reqwest::Client::builder`, `reqwest::get` | Outbound HTTP that skips the SSRF policy and the test fakes | `Egress` (`safe` or `trusted`) |
| `std::env::var`, `std::env::var_os`, `std::env::vars` | Settings read from scattered places, outside the one settings table (part 01 §1a) | `Settings`, parsed once at startup and passed down |
| `std::fs::read`, `std::fs::write`, `std::fs::read_to_string`, `std::fs::File::open`, `std::fs::File::create`, `std::fs::create_dir_all`, `std::fs::remove_file` | Blocking file I/O on the async runtime, outside `Storage` | `Storage`, or `tokio::fs` in startup code |
| `mttx_api::access::Caller::__from_session`, `mttx_api::access::Caller::__from_bearer` | Callers are built only by the auth guards in `crates/api-backend/src/auth.rs`. This replaces today's `AccountCaller`, `TenantCaller` and `AdminOrScopeCaller` entries. | The auth guards |

**`disallowed-types`:**

| Banned | Use instead |
|---|---|
| `std::time::Instant` | `tokio::time::Instant` |
| `std::collections::HashMap`, `std::collections::HashSet`, `std::hash::RandomState` | `BTreeMap`/`BTreeSet`. Where order is never observed, the `FixedHashMap`/`FixedHashSet` aliases over a fixed-seed hasher. Banning the types also catches `default()`, `collect()`, `from()` and serde. |
| `rand::rngs::SysRng`, `rand::rngs::ThreadRng`, `getrandom::SysRng` (OS randomness, including as an `RngCore` for key generation) | `Entropy`'s `RngCore` |
| `std::sync::Mutex`, `std::sync::RwLock` (workspace-wide; a crate-level `clippy.toml` would replace the workspace one, not merge with it) | `tokio::sync`, or `parking_lot` for locks never held across `.await` |

**`disallowed-macros`:** `tokio::select` and `futures::select`. Without `biased;`, they pick a starting branch from an OS-seeded RNG, which wouldn't replay. Allowed only with `biased;`, behind an `#[expect]`.

**`await-holding-invalid-types`:** `parking_lot::MutexGuard`, `parking_lot::RwLockReadGuard`, `parking_lot::RwLockWriteGuard` and `tracing::span::Entered`.

**Where the rules are switched off.** An `#[expect(clippy::disallowed_methods, reason = "…")]` always names why. They're switched off only:

- inside the production implementations of `Clock`, `Entropy`, `Egress` and `ApiState::spawn`;
- in the `Settings` loader;
- in the SQLite worker-thread mode, the file-mode setup in `depot-sqlite` (`lib.rs:106`), `storage-fs`, and the module defining `FixedHashMap`/`FixedHashSet`;
- in `crates/sim`'s setup, which loads regression traces (with `include_str!` where possible);
- at crate level in crates that never run inside the test world: `apps/mattrax` (`main`, `telemetry`, `serve` wiring), `apps/mttx` (it reads `MTTX_OIDC_TOKEN` and the GitHub Actions variables and passes them into `mttx-client`, which no longer reads the environment itself, `client/src/credentials.rs`, `client.rs`), the shell modules of `android-dm-engine` (runtime, `http.rs`, store; its `Agent` machine is held to the rules), `aws` and `storage-s3`;
- in test code (`#[cfg(test)]`, `crates/testkit`, `tests/`), except `crates/sim`, which is held to the same rules as the code it tests.

Before merging, the table is verified by running clippy on a fixture file that uses every banned item and expecting one error for each.

**What lints can't see** is code inside dependencies, such as threads started by `sqlx` or `reqwest` internals. The test world backs the lints up at runtime:

- `Egress` refuses unknown hosts;
- the world never constructs the thread-spawning adapters (same-thread SQLite, in-memory storage);
- `--twice` in separate processes catches any nondeterminism that still gets through.


Tests that need these seams (`TestServerBuilder`, `crates/sim`) set them. The production defaults are the only other implementations.
## Verification

- `cargo clippy --workspace --all-targets -D warnings` passes with the lints above. Every `#[expect]` names its reason and sits in one of the places listed.
- A test builds two `ApiState`s on one depot and checks that an approval transition, a SAML replay marker and the heartbeat lease all hold across both. The second replica can't heartbeat within the hour.
- Depot conformance tests for `ephemeral_*` pass on SQLite and MySQL.
- A grep finds no `Mutex<HashMap`, `HashSet` or `ExpiringMap` left in `api-backend`, outside the self-rebuilding caches.