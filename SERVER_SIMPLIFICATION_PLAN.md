# Server Schema and API Simplification

Status: for review
Date: 2026-12-22
Related: `OIDC_PLAN.md`, `CLI_AUTH_DPOP_PLAN.md`, `TENANT_FLOWS.md`, `PLATFORM_MERGE_PLAN.md`

This is the target schema and API of the Mattrax server after the auth refactor, with each change traced to the decision that allows it. It is part of the same work and lands in the order of `OIDC_PLAN.md`'s implementation steps. Schema changes edit `0001_init.sql` directly in both depots. `0002_tenant_sso_domains.sql` is folded in (or deleted) and the migration list is reset to one file.

## Decisions this rests on

| Decision | Source |
|---|---|
| The server stores no credentials. People sign in only through tenant IdPs | `OIDC_PLAN.md` §2 |
| A session belongs to one tenant and lasts as long as the IdP grant | `OIDC_PLAN.md` §2a-ii |
| Access comes from RBAC (`tenant.roles`, `tenant.access`), not email lists | `OIDC_PLAN.md` §2a |
| Enrollment is self-service through `devices:self-enroll`. No links, tokens or codes | `OIDC_PLAN.md` §2d |
| **Every OAuth client uses DPoP.** One token kind, no refresh tokens | this plan |
| **Third-party clients are derived from their `client_id`.** No registration | this plan |
| **The CLI signs in only by polling** (the device flow), with the code confirmed in the browser. No loopback flow | this plan |
| Short-lived rows go in `ephemeral_values` | this plan, `OIDC_PLAN.md` §2c |
| No service outbox. APNs signing is synchronous | `OIDC_PLAN.md` §2b |
| Scopes stay fine-grained | this plan |
| Per-platform tables are merged later | `PLATFORM_MERGE_PLAN.md` |

## OAuth after the refactor

- **One token kind.** Every access token is DPoP-bound (`jkt` set when it is issued) and belongs to a session. It has no expiry of its own: it dies when its session is revoked. A session is revoked by sign-out, by a failed IdP refresh, when the rules no longer match, or when `max_session_age` passes (SAML and IdPs that don't issue refresh tokens). Every request checks the token in the database, so revocation is immediate.
  - Removed: the `refresh_tokens` table, the `refresh_token` grant, bearer tokens, and the 30-day sliding expiry from `CLI_AUTH_DPOP_PLAN.md`.
- **Grants:**
  - `device_code`, which `mttx` uses on every machine;
  - `authorization_code` with PKCE, for third-party web and native clients.
- **CLI sign-in by polling:**
  1. `mttx` calls `/oauth/device_authorization` and gets a URL and a code.
  2. It opens the browser if it can, otherwise prints the URL. It always shows the code.
  3. The approval page shows the code and asks "Does your terminal show **ABCD-EFGH**?". The person then signs in through the tenant's IdP and approves.
  4. `mttx` polls `/oauth/token` with a DPoP proof and receives the bound token.

  This removes the CLI's loopback listener and redirect handling, and the authorization-code path for `mttx`.
- **Derived third-party clients.** A `client_id` is either an `https` origin (web client), or `http://127.0.0.1` / `http://[::1]` / `http://localhost` (native tool, any port).
  - Redirect URIs must be on that origin, or a loopback address for native clients.
  - Nothing is registered or fetched.
  - The consent page shows the origin and the requested scopes, every time a new session is created. There is no stored consent.
  - `mttx-cli` and the web UI are built-in client IDs.
  - Removed: `/oauth/register` and the `oauth_clients` table.
- **Authorization requests, codes and device codes** go in `ephemeral_values`, as encrypted JSON with expiry. Codes are single-use through `ephemeral_take`. Removed: the `oauth_requests` table.

## Schema

### Removed (13 tables)

| Table | Why it can go |
|---|---|
| `tenant_accounts` | Sessions are per tenant, and access comes from rules |
| `deployment_accounts` | Same. The lockout check evaluates the new configuration's rules |
| `logins` | No email codes |
| `passkeys` | No passkeys |
| `refresh_tokens` | DPoP for every client, and tokens live as long as their session |
| `oauth_clients` | Clients are derived from `client_id` |
| `oauth_requests` | Moved to `ephemeral_values` |
| `enrollment_sessions` | Moved to `ephemeral_values`. Its email-code columns (`email`, `code_sha256`) go entirely |
| `apple_scep_challenges` | Moved to `ephemeral_values` (single-use with expiry) |
| `enrollment_tokens` | No enrollment links |
| `apple_enrollments` | No enrollment links. The Apple page is per tenant, behind sign-in |
| `service_outbox` | APNs signing is synchronous |
| `tenant_sso_domains` (`0002`) | Only used to find a tenant's providers from an email domain at sign-in (`sso.rs` `sync_sso_domains`, `tenant_list_by_sso_domain`), which isn't needed when a person signs in to a known tenant. Checked: nothing else uses it |

### Added (2 tables)

- `ephemeral_values (kind, key, value, expires_at)` and `rate_limits`, defined in `OIDC_PLAN.md` §2c.

### Changed

**`sessions`:**

```sql
CREATE TABLE sessions (
  id                 TEXT PRIMARY KEY,
  tenant_id          TEXT NOT NULL REFERENCES tenants(id),
  provider_id        TEXT NOT NULL,
  subject            TEXT NOT NULL,
  email              TEXT NULL,
  claims             TEXT NOT NULL,        -- JSON snapshot
  claims_checked_at  TEXT NOT NULL,
  idp_refresh_token  BLOB NULL,            -- encrypted
  kind               TEXT NOT NULL CHECK (kind IN ('browser','oauth')),
  client_id          TEXT NULL,            -- oauth sessions
  created_at         TEXT NOT NULL,
  expires_at         TEXT NULL,            -- only max_session_age providers
  revoked_at         TEXT NULL
);
```

- `principal` is dropped. Administrator or user is computed on every request from the claims and the current rules.
- The long default `scopes` string moves to the tokens.
- `idp` is replaced by `provider_id`.

**`api_tokens`:** `id, session_id, secret_sha256, jkt NOT NULL, scopes, created_at, last_used_at`.

- `email` and `expires_at` are dropped: the session carries them.

**`tenant_service_links`:**

- Keep `link_id`, `status`, `encrypted_private_key` and `next_private_key` (re-key).
- Replace the four `last_error_*` columns and `last_success_at` with `last_heartbeat_at` and `last_error` (JSON).
- Drop `apns_expiry_notice`: Cloud Services emails the organisation.
- Keep `billing_status`, now taken from the heartbeat response.

**`apple_apns_requests`:** states shrink to `created → signed → imported`. The outbox-driven states (`queued`, `expired`) go away.

**`deployments.created_by` / `approved_by`:** the `Actor` JSON becomes `Administrator { provider, subject, email }` or `Oidc { rule, issuer, subject, claims }`.

**`tenants`:** unchanged.

### Count

40 tables today → **29** after this refactor → **26** after `PLATFORM_MERGE_PLAN.md`.

## API routes

### Removed

| Route | Why |
|---|---|
| `POST /auth/email/start`, `POST /auth/email/verify` | No email codes |
| `POST /auth/passkey/options`, `POST /auth/passkey/verify` | No passkeys |
| `POST /oauth/register` | Derived clients |
| `refresh_token` grant on `POST /oauth/token` | No refresh tokens |
| `GET /me` | Merged into `GET /session` |
| `GET /auth/session`, `DELETE /auth/session` | Merged into `/session` |
| `GET /tenants` (for sessions) | A session sees only its own tenant. Kept only for the admin token |
| `GET /tenants/:tenant/services/outbox/:id`, `POST /tenants/:tenant/services/retry` | No outbox |
| `POST /tenants/:tenant/services/cloud/checkout`, `POST /tenants/:tenant/services/cloud/portal` | Billing happens on mattrax.app |
| `POST /tenants/:tenant/services/link` (user-code flow) | Replaced by the connect flow |
| `/auth/sso/:provider/callback`, `/auth/sso/:provider/acs` | Replaced by one fixed callback and ACS each |
| `POST /tenants/:tenant/enrollments`, `GET /enroll/apple/:token`, `GET /enroll/apple/:token/profile` | No enrollment links. Replaced by sign-in-gated self-enrollment |

### Changed or new

| Route | Purpose |
|---|---|
| `GET /session`, `DELETE /session` | Who am I (tenant, provider, email, role, scopes); sign out, revoking the session and its tokens |
| `GET /auth/sso/providers?tenant=…` | The tenant's sign-in options, for its login page |
| `GET /auth/sso/start?tenant=…&provider=…` | Starts OIDC or SAML |
| `GET /auth/sso/callback`, `POST /auth/sso/acs` | One OIDC callback and one SAML ACS per server. The provider comes from the signed `state` or `RelayState`. IdPs configure one URL |
| `GET /oauth/requests/:id`, `POST /oauth/requests/:id` | Consent and device-code approval (renamed from `/auth/requests/:id`) |
| `POST /tenants` | Genesis creation: setup key or admin token, or a completed Cloud Services approval in `cloud` mode |
| `POST /tenants/:tenant/services/connect`, `GET /services/connect/callback` | The connect flow (`TENANT_FLOWS.md`) |
| `POST /tenants/:tenant/apple/apns/requests` | Signs the CSR synchronously and returns it. A Cloud Services failure returns 503 with the user-facing message |
| `GET /health` | Also reports the Cloud Services mode and whether setup is pending |
| `GET /enroll/apple?tenant=…`, `GET /enroll/apple/profile` | Apple self-enrollment: sign in, check `devices:self-enroll`, download a profile with a single-use SCEP challenge |
| Every authenticated endpoint | Checks one permission from the caller's roles (intersected with token scopes) instead of fixed roles |

### Unchanged

- Files and blobs.
- Deployments, including config, approve and promote.
- Secrets.
- Devices and device actions.
- The Android `/enroll/:session` approval (sign in through the tenant's IdP, needs `devices:self-enroll`; the email-code path is removed).
- `/oauth/authorize`, `/oauth/token`, `/oauth/revoke`, `/oauth/device_authorization` and the metadata routes.
- `GET` / `DELETE /tenants/:tenant`, and restore.
- Apple and Android device protocol routes.

### Config schema

- Removed: `accounts:`, `tenant.ci` and `Registration`.
- Removed: `allowed_domains`, `tenant.apple.enrollment.code`, `tenant.android.enrollment.token_ttl_minutes`.
- Added: `tenant.roles`, `tenant.access`, and `authorization_params` and `max_session_age` on providers.

## Crates and code removed

- `crates/api-backend`: `login.rs`, the credential handlers in `auth_ui.rs`, `mail.rs` and `mail/`, the outbox in `services.rs`, most of `cloud.rs`, and the DCR, refresh and loopback code in `oauth.rs`.
- `crates/aws/src/ses.rs`.
- `crates/domain/src/oauth.rs`: the WebAuthn types.
- The WebAuthn dependency.
- `apps/mattrax/web/src/routes/{login-code,passkey}.tsx` and `lib/webauthn.ts`.
- `apps/mttx`: `enrollment create/show`, the loopback sign-in, refresh handling, `services retry`, and `services link --code/--no-open`.

## Order

This follows `OIDC_PLAN.md`'s implementation steps:

1. **Shared verifier, RBAC and workload OIDC.** No database change, only config (`tenant.roles`, `tenant.access`).
2. **Stateless foundation:** `ephemeral_values`, `rate_limits` and the client IP fix.
3. **OAuth:** DPoP for every client, derived clients, polling-only CLI. Drop `refresh_tokens`, `oauth_clients` and `oauth_requests`.
4. **Sessions and SSO:** the new `sessions` shape, fixed callback and ACS, and `/session`. Drop `tenant_accounts`, `deployment_accounts` and `tenant_sso_domains`.
5. **Genesis and connect flow:** `POST /tenants` and the `services/connect` routes.
6. **Enrollment through roles:** drop `enrollment_tokens` and `apple_enrollments` and their routes, and add the Apple self-enrollment page.
7. **Remove credentials, mail and the outbox:** `logins`, `passkeys`, `service_outbox` and `apple_scep_challenges`, plus moving `enrollment_sessions` to `ephemeral_values`.
8. **`PLATFORM_MERGE_PLAN.md`.**

## Also decided

- **CI keys are dropped.** `tenant.ci.keys`, `MTTX_KEY`, `mttx ci-key` and `Actor::CiKey` from `CLI_AUTH_DPOP_PLAN.md` are not built. Workload OIDC (`tenant.access` issuer entries) is the only workload mechanism. CI without OIDC runs `mttx auth login` on the runner.
- **`allowed_domains` and the per-provider rules are removed.** `tenant.access` decides everything (`OIDC_PLAN.md` §2a). Removed: `parse_domains`, `domain_matches` and the domain checks in `sso.rs`.
- **`mttx enrollment *` is removed**, along with its API (`OIDC_PLAN.md` §2d).

## Open questions

None.
