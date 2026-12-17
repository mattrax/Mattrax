# Apple MDM Plan

**Status:** Ready

Port Apple MDM from the old `mattrax/mttx` repository (called **old mttx** below, to keep it apart from the `mttx` CLI) into this repository. Apple settings come from `mdm/mattrax.yaml` like everything else. A new hosted Worker at `services.mattrax.app` signs APNs CSRs, so self-hosters don't need an Apple MDM vendor certificate.

## Decisions

| Area | Decision |
| --- | --- |
| Scope | Port what old mttx does today, adapted to this repo. No ADE/ABM, VPP, FileVault, software updates or scripts. |
| DDM | Keep it: check-in, declarations, legacy profile delivery, and custom declaration and certificate policies. |
| Policies | Mostly `.mobileconfig` files listed under `policies:`. An entry can be a path or an object with `raw` and `conditions`. |
| Profile signing | Leave signed profiles unchanged. Sign unsigned profiles with the tenant's Apple CA. `raw: true` skips signing. Validation warns that profiles signed by the tenant CA show as unverified on devices, unless `raw: true`. |
| Targeting | Per-policy `conditions` that the server checks against the facts each device reports. No groups yet. |
| Secrets | Secrets become versioned (§3.3), and every reference names a version. A new deployment may only reference the latest version. This replaces copying secret values into deployments. |
| APNs secrets | `tenant.apple.apns` points at the certificate and key with versioned `!Secret` references. The server generates the key and stores it in the secret itself, so the CLI never handles it. |
| CSR signing | A Rust Cloudflare Worker at `services.mattrax.app` signs CSRs after an email code and a Turnstile check. Any verified person can use it, with rate limits. Mattrax Cloud and self-hosted servers use the same flow. |
| Push | Each server sends pushes to Apple itself over HTTP/2. The Worker never sees push tokens or keys. |

## 1. Shape

```yaml
tenant:
  name: Acme School Inc.
  apple:
    enrollment:
      max_devices: 100        # omit for unlimited
      asset_tag: false
      # code: !Secret acme-apple-enrollment-code
    apns:
      apple_id: it@acme.example   # must stay the same across renewals, see §5.5
      certificate: !Secret apple-apns-cert@2
      private_key: !Secret apple-apns-key@2

policies:
  - policies/hello_android.yaml
  - path: policies/apple/wifi.mobileconfig
    conditions:
      os: ios
      os_version: ">= 17"
  - path: policies/apple/restrictions.mobileconfig
    raw: true
```

```
Git repo (mdm/mattrax.yaml, *.mobileconfig, declarations)
   │  mttx validate / deployment create
   ▼
Mattrax server ── HTTP/2 push ──────────────► Apple APNs
   │  ▲
   │  └── SCEP, MDM check-in, DDM ◄────────── Apple devices
   │
   └── CSR signing request ──► services.mattrax.app (Worker + D1)
                                   ▲
Admin browser ─── email code + Turnstile ┘
Admin browser ─── signed CSR plist ──► Apple Push Certificates Portal ──► cert.pem ──► mttx apple apns import
```

The admin still has to sign in to Apple's Push Certificates Portal with their own Apple ID. Apple has no API for that step.

### Not in this pass

- ABM/ASM, ADE, VPP, Managed Apple Account sync.
- Software, scripts, software updates, FileVault escrow, Lost Mode.
- Old mttx's `com.mattrax.script` payloads. This repo's `apps/mattraxd` is not touched.
- Shared iPad user management beyond the user-channel handling old mttx already has.
- Dashboard UI for Apple settings.
- Any other hosted service (billing, licences).

## 2. What moves from old mttx

The protocol and policy logic is worth porting. Its API, dashboard and Go sidecar are tied to the old design, so they get replaced. We don't keep compatibility with the old database or API, and we don't migrate its data.

| Old mttx | New home |
| --- | --- |
| `mx-apple` check-in and command handlers | `apple-dm-protocol` (wire types) and `api-backend/src/apple.rs` (routes, state) |
| `mx-apple/src/dcm.rs`, `mx-apple-types` | `apple-dm-protocol` and `apple-dm-policy` |
| `mx-apple/src/apns_queue.rs` | APNs push worker in `api-backend` |
| `mx-apple/src/scep.rs`, `go/scepserver` | New `crates/scep`, pure Rust, no sidecar |
| `get_mdm_client_identity.rs`, `mx-crypto`, `apple-certs` | New `crates/apple-certs`, with OpenSSL replaced so it builds for wasm |
| `mx-policy` (Apple parts), `mx-mobileconfig` | `apple-dm-policy` |
| `mx-api` Apple routes | `tenant.apple` config, new API endpoints and `mttx` commands |
| `device_apple`, `device_user`, `apple_push_certs` migrations | New depot tables (§5.6) |
| `mx-cloud` CSR signing | `services-*` crates and `apps/services` |

## 3. Configuration

All new types go in `mttx-config`, so the CLI, the server and the JSON Schema share one definition.

### 3.1 `tenant.apple`

```rust
pub struct AppleConfig {
    pub enrollment: Option<AppleEnrollment>,
    pub apns: Option<AppleApns>,
}

pub struct AppleEnrollment {
    pub code: Option<Text>,          // plain or !Secret
    pub max_devices: Option<u32>,    // None = unlimited
    pub asset_tag: Option<bool>,
}

pub struct AppleApns {
    pub apple_id: String,            // informational, see below
    pub certificate: SecretRef,      // !Secret name@version only
    pub private_key: SecretRef,      // !Secret name@version only
}
```

- Apple management is off when `tenant.apple` is absent. Apple enrollment is off when `enrollment` is absent.
- `certificate` and `private_key` must be `!Secret`. The resolver rejects inline values.
- `apple_id` is a note for humans. Nothing can check it: the email check at `services.mattrax.app` doesn't prove who owns the Apple ID, and Apple's certificate doesn't contain one. It's in Git so the next person renewing uses the same Apple ID.
- During deployment validation, the server decrypts the secrets and checks them: the chain goes up to Apple, the dates are valid, the topic starts with `com.apple.mgmt.`, and the key matches the certificate. Topic and expiry come from the certificate, never from YAML.
- A deployment with Apple policies or Apple enrollment fails validation unless there is a valid `apns` block.

A renewal creates new secret versions (§3.3), so changing the certificate is a reviewed diff to `mdm/mattrax.yaml`. Devices keep using the old certificate until someone promotes a deployment that references the new versions.

### 3.2 Policy entries

`ResolvedConfig.policies` changes from `Vec<AndroidPolicy>` to `Vec<PolicyEntry>`:

```rust
pub enum PolicyEntry {
    Android(AndroidPolicy),
    Apple(ApplePolicy),
}

pub struct ApplePolicy {
    pub source: String,                  // path relative to the config root; stable identity
    pub kind: ApplePolicyKind,           // Profile | Declaration | Certificate
    pub raw: bool,
    pub conditions: Option<PolicyConditions>,
    pub content: ApplePolicyContent,     // validated bytes + SHA-256
}
```

- A plain string entry picks its type from the file extension. `.yaml` and `.json` files are Android policies. `.mobileconfig` and `.plist` files are Apple profiles. Declarations and certificates need an explicit `kind:`. The resolver reports an error for any file it can't classify.
- Profile validation parses the plist, enforces a size limit, and rejects `com.apple.mdm` payloads. It runs even when `raw: true`.
- `raw: true` only turns off signing. The server sends the bytes exactly as written.
- An unsigned profile without `raw: true` gets signed by the tenant CA, which devices don't trust, so they show it as unverified. `mttx validate` and deployment validation warn about each of these profiles. The warning doesn't block the deployment.
- Conditions support two keys at first. `os` is one of `macos`, `ios`, `ipados`, `tvos`, `visionos`. `os_version` is a constraint such as `">= 14, < 18"`. Unknown keys and bad constraints are errors reported against the source line.
- The resolved config embeds the profile bytes and their hash, so a deployment is self-contained and can be validated offline.
- `mttx policies validate` accepts Apple files as well as Android ones.

### 3.3 Versioned secrets

This change applies to every secret, not just Apple's, and it comes before the Apple work (§10 step 0).

**Today:** `secrets` holds one value per name, and `PUT` overwrites it. Creating a deployment copies every value it references into `deployment_secrets`. The config's `!Secret name` gives no hint that the value behind the name changed, so a rotated credential never shows up in review.

**New model:**

- Secret versions are immutable. `mttx secret create <name>` (`PUT /tenants/:tenant/secrets/:name`) always adds a new version, numbered from 1 for each name, and prints the reference to use, for example `!Secret apple-apns-cert@2`. Nothing overwrites a value.
- Every reference names a version: `!Secret name@version`, or `{"$secret": "name", "version": 2}` in JSON. A reference without a version is a config error. This includes `Text` fields such as `tenant.support.email`.
- Deployment creation rejects any reference that isn't the latest live version of its secret. A rotation therefore always comes with a config change, and a new deployment can't quietly go back to an old credential. Online `mttx validate` reports the same error early.
- A deployment stores only the `(name, version)` pairs it references, and the server reads values from `secret_versions`. `deployment_secrets` goes away, and `sso.rs` and the Apple code read through the same lookup.
- `mttx secret delete <name>` soft-deletes the secret. New deployments can't reference it any more, and it drops out of `mttx secret ls` unless `--all` is passed. The server keeps a version for as long as any deployment references it, so older deployments keep working and you can still roll back to them. Versions that no deployment references are purged. Tenant purge removes everything.
- Rolling back means promoting the earlier deployment, which still points at its own versions.
- Remove `redeploy` (`POST /deployments/:version/redeploy`, `mttx secret create --redeploy`). It existed so a new secret value could go live without the repository: it reused an old config hash with the current secret values. Now a new value means a new version, which means a config change, so the normal `mttx deployment create` path covers it.
- Migration: each existing secret becomes version 1, and `mdm/mattrax.yaml` changes to `@1` references. We keep no compatibility for unversioned references.

Depot changes: `secret_versions(tenant_id, name, version, envelope, created_at, deleted_at)` replaces `secrets`, and `deployment_secret_refs(tenant_id, deployment, name, version)` replaces `deployment_secrets`. Both backends need conformance tests for the latest-version check, soft delete, and keeping versions that deployments still reference.

## 4. Crates

| Crate/app | Responsibility |
| --- | --- |
| `crates/apple-certs` | Apple root and WWDR chains, plus CSR, PEM and CMS helpers. Must build for wasm because the Worker uses it. |
| `crates/scep` | SCEP server protocol: GetCACert, PKCSReq, CertRep and renewal. |
| `crates/apple-dm-protocol` | Wire types for check-in, commands, DDM, and the enrollment profile. |
| `crates/apple-dm-policy` | Profile parsing and validation, condition evaluation, compiling declarations, content tokens. No I/O. |
| `crates/config`, `crates/api`, `crates/depot*` | Config schema, endpoint definitions, tables and conformance tests. |
| `crates/api-backend` | Apple routes, the tenant CA, enrollment, check-in, DDM, the APNs push worker, and the APNs link and import handlers. |
| `crates/services-api` | The Worker's endpoint contract and DTOs. |
| `crates/services-backend` | The link state machine, email codes, Turnstile, rate limits and CSR signing. Clock, store, email, Turnstile and the signing key are passed in as traits. |
| `crates/services-client` | Typed client for the server and CLI. |
| `apps/services` | The `workers-rs` Worker: D1, `send_email`, Turnstile and the HTML pages. |
| `apps/mttx`, `apps/mattrax` | CLI commands. The server mounts the routes and starts the workers. |

These names follow the existing `android-dm-*` split. Shared crates must build for wasm. Native-only code, such as HTTP/2 push, stays in `api-backend`.

## 5. Server

### 5.1 Routes

Device-facing, outside bearer auth:

| Route | Purpose |
| --- | --- |
| `GET /enroll/apple/:id` | Enrollment page: asks for the code if one is set, then offers the profile download. Reuse the existing `/enroll` UI if it fits. |
| `GET /enroll/apple/:id/profile` | Signed enrollment profile with SCEP and MDM payloads. |
| `GET/POST /mdm/apple/scep/:id` | SCEP. |
| `GET/POST /mdm/apple/mdm` | Check-in and command results, with `Mdm-Signature` verified. |
| `GET /mdm/apple/assets/:policy` | Profiles and certificate assets referenced by declarations. The device authenticates with its MDM identity (§5.4). |

Admin API:

| Endpoint | Purpose |
| --- | --- |
| `POST /tenants/:tenant/apple/apns/requests` | Start a CSR signing request. |
| `GET /tenants/:tenant/apple/apns/requests/:id` | Poll it. The server polls the Worker on demand, so there's no background job. |
| `POST /tenants/:tenant/apple/apns/import` | Import Apple's certificate and write both secrets. |
| `GET /tenants/:tenant/apple/apns` | Topic, fingerprint, expiry, any pending request, and history. |
| `POST /tenants/:tenant/enrollments/apple` | Create an enrollment link, alongside `/enrollments/android`. |
| Existing `/devices`, `/devices/:device`, `/devices/:device/unenroll` | Add a platform filter and Apple fields to the existing endpoints. |

### 5.2 PKI and enrollment

- Apple SCEP needs RSA, so each tenant gets an RSA CA for Apple, separate from the Android ECDSA CA. The server creates it the first time Apple management is used. The key is encrypted with `SecretCrypto` and stored under `tenants/{tenant}/apple/`. The existing lease mechanism stops two replicas from creating it at the same time.
- The CA lasts five years. When it rotates, the old certificate stays trusted until the last identity it issued expires.
- A SCEP challenge is short-lived, single-use, and tied to one tenant and one enrollment.
- Each issued certificate gets an issuance record. An MDM request is accepted only when its CMS signature chains to the tenant CA **and** its certificate matches an issuance record. A UDID or certificate subject alone is never trusted.
- The enrollment profile sets `ServerURL`, the `Topic` from the APNs certificate, `SignMessage`, `CheckOutWhenRemoved`, and the access rights old mttx used. The tenant CA signs it.

### 5.3 Check-in and DDM

- The server handles `Authenticate`, `TokenUpdate`, `CheckOut`, `UserAuthenticate`, `DeclarativeManagement`, `GetBootstrapToken` and `SetBootstrapToken`. For `GetToken` it returns an explicit error; old mttx had `todo!()` there.
- `Authenticate` creates or updates the device. `TokenUpdate` stores the push credentials, marks the device enrolled and sends a push. `CheckOut` marks the device unenrolled and clears its push credentials.
- An unknown or revoked certificate gets a rejection, never an unenroll. A transient error must not unenroll a device.
- `DeclarativeManagement` serves `tokens`, `declaration-items`, `declaration/...` and `status`. Status reports update the device's facts.
- Profiles become `com.apple.configuration.legacy` declarations. Certificates become `com.apple.configuration.security.certificate` declarations with assets. Custom declarations pass through unchanged.
- Commands such as unenroll and refresh go in an `apple_commands` queue. Each command is delivered once, and recording its result can safely run twice.
- Old mttx's user channel comes across: user tokens and routing of user-channel results.

### 5.4 Conditions and manifests

When a deployment is created, the server compiles each Apple policy into an immutable, content-addressed declaration.

On each check-in, or whenever a device's facts change, the server checks every policy's conditions against those facts. The matching declarations make up the device's manifest. The manifest token is a hash of their identifiers and tokens, so a device that drifts in or out of a condition sees a new token on its next sync. When a deployment is promoted, the server sends a push to every Apple device.

Device facts choose which policies apply. They are never used for authorisation.

Devices fetch a legacy profile's `ProfileURL` and asset URLs (with `Authentication.Type: MDM`) using MDM request semantics: the request carries the device identity, the same way a check-in does. The asset route reuses the check-in middleware: it verifies `Mdm-Signature`, looks up the device from its issued certificate, and checks that the policy still applies to that device. URLs carry no device token, so a leaked URL is useless on its own. The simulated client test and the real-device checklist both cover this.

### 5.5 APNs push

- The push worker reads the APNs certificate and key from the tenant's active deployment, never from a cache shared between tenants. It sends `{"mdm": push_magic}` over HTTP/2.
- It retries with bounded backoff. When Apple rejects a token for good, the worker clears it.
- A missing, expired or mismatched certificate shows up in tenant status. It must not fail silently.
- **The topic must not change.** A certificate from a different Apple ID has a new topic, and every enrolled device would have to re-enroll. Import and deployment validation refuse a topic change unless the admin passes an explicit `--allow-topic-change`.
- Expiry is the most likely outage: the certificate lasts one year, and a renewed one does nothing until promoted. `mttx validate` and tenant status warn 30 days before expiry, and warn again if an imported certificate isn't in the active deployment yet.

### 5.6 Depot

New SQLite and MySQL tables, with conformance tests:

- `apple_devices`: identifiers, OS and model, enrollment state, certificate binding, push credentials, bootstrap token, facts, manifest token.
- `apple_user_channels`
- `apple_enrollments`: hashed tokens, expiry, device cap.
- `apple_ca` and `apple_issued_certificates`
- `apple_commands`
- `apple_apns_requests`: the encrypted pending key, the CSR, the Worker link id and poll token, and the state.

Blobs go under `tenants/{tenant}/apple/`, so purging a tenant removes them.

## 6. APNs linking via `services.mattrax.app`

### 6.1 Why

Apple accepts a push CSR only when an MDM vendor certificate has signed it. Mattrax keeps its vendor key in the Worker alone and signs each tenant's public CSR once a person has been verified. The tenant's private key stays on the tenant's server.

### 6.2 Flow

1. `mttx apple apns setup` calls `POST /tenants/:tenant/apple/apns/requests`. On renewal it reads `apple_id` and the secret names from `tenant.apple.apns`. On first setup there is no `apns` block yet: every reference needs a version, and no secret exists to point at. Setup asks for the Apple ID and uses the default names `apple-apns-cert` and `apple-apns-key`.
2. The server generates an RSA-2048 key and CSR, encrypts the key into `apple_apns_requests`, and calls the Worker's `POST /v1/apns/links` with the CSR, the tenant name and the server origin. The Worker returns a `link_id`, a `poll_token` and a `verification_url`.
3. The CLI opens `verification_url`. In the browser the admin enters an email address and the code sent to it, passes Turnstile, then approves after seeing the tenant, the server origin and the CSR fingerprint. Every signing, renewals included, needs a fresh code.
4. The Worker signs the CSR (PKCS#1 v1.5, SHA-256) and builds Apple's plist.
5. The CLI polls the server, which fetches the plist from the Worker using the poll token. The CLI writes it to `apple-apns-csr.plist` and tells the admin to upload it at `identity.apple.com/pushcert` using the configured `apple_id`.
6. `mttx apple apns import cert.pem` sends the certificate to the server. The server checks the chain, dates and topic (§5.5), and checks that the certificate matches the pending key. It then creates a new version of each secret named in the config. The CLI prints the new references (`apple-apns-cert@3`, `apple-apns-key@3`), the topic, fingerprint and dates. It then offers to write the `apns` block to `mdm/mattrax.yaml`, or update it, so the config is valid at every step.
7. The admin commits the reference change, then creates, approves and promotes a deployment.

An admin who already has a certificate and key can skip setup: they run `mttx secret create` for both names and update the references.

### 6.3 Worker API

| Endpoint | Auth | Purpose |
| --- | --- | --- |
| `POST /v1/apns/links` | none, rate limited | Create a link from the CSR and tenant metadata. |
| `POST /v1/apns/links/:id/email` | link + Turnstile | Send a code. |
| `POST /v1/apns/links/:id/verify` | link + Turnstile | Check the code. |
| `POST /v1/apns/links/:id/approve` | verified session | Sign the CSR. Calling it again has no further effect. |
| `GET /v1/apns/links/:id` | poll token | Status, and the signed plist once it exists. |

The page at `/link/:id` hosts the email, Turnstile and consent steps, and covers the expired and denied states.

D1 tables use the prefix `services_apns_`. Codes, poll tokens and session tokens are stored only as hashes. Codes expire quickly, allow only a few attempts, and are rate limited per email, per link and per IP. The Worker never logs codes, tokens or keys.

Worker secrets: `APPLE_VENDOR_CERT`, `APPLE_VENDOR_KEY`, `TURNSTILE_SECRET`, plus the `EMAIL` and `DB` bindings. The health check fails if the vendor identity is missing or invalid.

### 6.4 Where state lives

- **Git:** `apple_id`, secret names, enrollment settings and policies.
- **Versioned secrets:** the certificate and key. Git records which version each deployment uses.
- **Depot:** pending requests and certificate history (topic, fingerprint, dates). `mttx apple apns status` shows these.
- **Worker D1:** the verified email, timestamps, the CSR hash and the signing state.

Timestamps and renewal state stay out of YAML. They change on their own, so they would cause churn and drift if kept in Git.

## 7. CLI

- `mttx apple apns setup | import <cert> | status`
- `mttx enrollment create --platform apple`, `mttx enrollment show`
- `mttx devices list/get` gain a platform filter and Apple fields. `unenroll` works for Apple devices.
- `mttx policies validate` accepts Apple files.
- `mttx validate` adds Apple diagnostics: bad profile, missing secret, bad condition, missing `apns` block, certificate close to expiry. It warns about profiles that will be unverified. It reports secret references that are stale or have no version.

## 8. Security

- The vendor key exists only in the Worker. The tenant APNs key exists only in the pending request and in secrets, and is decrypted only for validation and push. No key or code appears in logs, errors or CLI output.
- The Worker caps request body sizes, compares secrets in constant time, keeps PII out of logs, and checks the CSR size and RSA modulus before signing.
- Device identity rests on consuming the SCEP challenge, matching the issuance record, verifying the CMS signature and binding to the tenant.

## 9. Testing

- Table-driven unit tests for plist, profile, condition and CMS handling.
- Depot conformance tests on SQLite and MySQL.
- `services-backend` tests with fake store, email, Turnstile and clock.
- A simulated Apple client test against a fake APNs: enroll, SCEP, check-in, `TokenUpdate`, manifest, condition change, unenroll.
- A manual checklist on real macOS and iOS devices: profile install, DDM, push and certificate renewal.

## 10. Order of work

0. Versioned secrets (§3.3), across config, API, depot, CLI and the existing SSO usage.
1. `apple-certs`, `apple-dm-protocol` and `apple-dm-policy`. The `tenant.apple` config, mixed policy entries, conditions and `mttx policies validate`.
2. SCEP, the tenant CA, depot tables, enrollment, and check-in (`Authenticate`, `TokenUpdate`, `CheckOut`). The device API and CLI.
3. Compiling declarations, the DDM endpoints, conditions and manifests, the user channel and bootstrap token, and the APNs push worker.
4. The services crates and Worker, and `mttx apple apns setup/import/status`.
5. Real-device testing, self-hosting and Worker deployment docs, observability.

## 11. Done when

- A self-hosted server with no Apple developer account can run setup, verify a person at `services.mattrax.app`, upload the plist to Apple, import the certificate and deploy, without a secret ever reaching Git or CLI output.
- Devices enroll, check in with signed messages, get declarations chosen by conditions, and wake up on pushes.
- `raw`, default signing and profile validation work as §3.2 describes.
- The conformance, `services-backend` and simulated-client tests pass.
