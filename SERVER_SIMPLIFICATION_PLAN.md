# Server Schema and API Simplification

Status: for review
Date: 2026-12-22
Related: `OIDC_PLAN.md`, `CLI_AUTH_DPOP_PLAN.md`, `TENANT_FLOWS.md`, `PLATFORM_MERGE_PLAN.md`

This is the target schema and API of the Mattrax server after the auth refactor, with each change traced to the decision that allows it. It is part of the same work and lands in the order of `OIDC_PLAN.md`'s implementation steps. Schema changes edit `0001_init.sql` directly in both depots. `0002_tenant_sso_domains.sql` is folded in (or deleted) and the migration list is reset to one file.

## Decisions this rests on

| Decision | Source |
|---|---|
| The server stores no credentials. People sign in only through tenant IdPs | `OIDC_PLAN.md` §2 |
| A session belongs to one identity (server + IdP), works in every tenant that trusts that IdP, and lasts as long as the IdP grant | `OIDC_PLAN.md` §2a-ii |
| Access comes from RBAC (`tenant.roles`, `tenant.access`), not email lists | `OIDC_PLAN.md` §2a |
| Enrollment is self-service through `devices:self-enroll`. No links, tokens or codes | `OIDC_PLAN.md` §2d |
| **Every OAuth client uses DPoP.** One token kind, no refresh tokens | this plan |
| **First-party OAuth clients only** (web UI, `mttx`). No authorization-code grant, consent page or token scopes | this plan |
| **The CLI signs in only by polling** (the device flow), with the code confirmed in the browser. No loopback flow | this plan |
| Short-lived rows go in `ephemeral_values` | this plan, `OIDC_PLAN.md` §2c |
| No service outbox. APNs signing is synchronous | `OIDC_PLAN.md` §2b |
| Permissions stay fine-grained, in roles rather than token scopes | this plan |
| **Approving a deployment activates it.** No separate promote | this plan |
| Per-platform tables are merged later | `PLATFORM_MERGE_PLAN.md` |

## OAuth after the refactor

- **First-party clients only.** The web UI signs in with a cookie through SSO. `mttx` uses the device flow. CI uses workload OIDC. There are no third-party OAuth clients for now; they can be added back later (for example for MCP clients).
  - Removed: `/oauth/authorize`, PKCE and the authorization-code grant, the consent page, derived clients, `/oauth/register`, the `oauth_clients` table and both `/.well-known` OAuth metadata routes (`mttx` knows the paths).
- **No token scopes.** With only first-party clients, a token can do whatever its person's roles allow. Permissions stay fine-grained; they just aren't requested per token.
- **A session is its own credential.** Tokens never outlive their session and are never refreshed, so a session has exactly one secret: a browser cookie (`jkt` null) or a DPoP-bound token (`jkt` set). The `api_tokens` table merges into `sessions`. Every sign-in (one browser, one `mttx` install) is its own session. A session is revoked by sign-out, by a failed IdP refresh, when the person has no permissions left, or when `max_session_age` passes (SAML and IdPs that don't issue refresh tokens). Every request looks the secret up in `sessions`, so revocation is immediate.
  - Removed: the `api_tokens` and `refresh_tokens` tables, the `refresh_token` grant, bearer tokens, `/oauth/revoke` (`DELETE /session` signs out any caller), and the 30-day sliding expiry from `CLI_AUTH_DPOP_PLAN.md`.
- **CLI sign-in by polling** (the only grant besides workload OIDC):
  1. `mttx` calls `/oauth/device_authorization` with the tenant and gets a URL and a code.
  2. It opens the browser if it can, otherwise prints the URL. It always shows the code.
  3. The approval page shows the code and asks "Does your terminal show **ABCD-EFGH**?". The person signs in through the tenant's IdP (or reuses the browser's session for the same IdP) and approves.
  4. `mttx` polls `/oauth/token` with a DPoP proof and receives the bound token.

  This removes the CLI's loopback listener and redirect handling.
- **One approval page for devices.** `GET` / `POST /approvals/:id` approves both a CLI sign-in and an Android enrollment. Both are a pending request in `ephemeral_values` with a code shown on the other device, approved by a signed-in person. This replaces `/auth/requests/:id`, `/enroll/:session/context` and `/enroll/:session`.
- **Pending requests and device codes** go in `ephemeral_values`, as encrypted JSON with expiry, taken once through `ephemeral_take`. Removed: the `oauth_requests` and `enrollment_sessions` tables.

## Schema

### Removed (14 tables)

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
| `api_tokens` | Merged into `sessions`: a session is its own credential |
| `service_outbox` | APNs signing is synchronous |
| `tenant_sso_domains` (`0002`) | Only used to find a tenant's providers from an email domain at sign-in (`sso.rs` `sync_sso_domains`, `tenant_list_by_sso_domain`), which isn't needed when a person signs in to a known tenant. Checked: nothing else uses it |

### Added (2 tables)

- `ephemeral_values (kind, key, value, expires_at)` and `rate_limits`, defined in `OIDC_PLAN.md` §2c.

### Changed

**`sessions`:**

```sql
CREATE TABLE sessions (
  id                 TEXT PRIMARY KEY,
  secret_sha256      BLOB NOT NULL UNIQUE,
  jkt                TEXT NULL,            -- DPoP thumbprint; null = browser cookie
  client_id          TEXT NOT NULL CHECK (client_id IN ('web','mttx-cli')),
  issuer             TEXT NOT NULL,        -- SAML: IdP entity ID
  idp_client_id      TEXT NULL,            -- SAML: null
  subject            TEXT NOT NULL,
  origin_tenant_id   TEXT NOT NULL REFERENCES tenants(id),
  origin_provider_id TEXT NOT NULL,        -- refreshes the session
  email              TEXT NULL,
  claims             TEXT NOT NULL,        -- JSON snapshot
  claims_checked_at  TEXT NOT NULL,
  idp_refresh_token  BLOB NULL,            -- encrypted
  created_at         TEXT NOT NULL,
  last_used_at       TEXT NULL,
  expires_at         TEXT NULL,            -- only max_session_age providers
  revoked_at         TEXT NULL
);
```

- `api_tokens` is merged in: `secret_sha256`, `jkt`, `client_id`, `last_used_at`. There are no token scopes.
- `kind` and `principal` are dropped. `jkt` tells a cookie from a DPoP token, and permissions are computed on every request from the claims and the tenant's `tenant.access`.
- `idp` is replaced by the identity (`issuer`, `idp_client_id`, `subject`) and the origin provider.
- Sessions with the same identity don't replace each other. A laptop browser and `mttx` are separate sign-ins.

**`tenant_service_links`:**

- Keep `link_id`, `status`, `encrypted_private_key` and `next_private_key` (re-key).
- Replace the four `last_error_*` columns and `last_success_at` with `last_heartbeat_at` and `last_error` (JSON).
- Drop `apns_expiry_notice`: Cloud Services emails the organisation.
- Keep `billing_status`, now taken from the heartbeat response.

**`apple_apns_requests`:** states shrink to `created → signed → imported`. The outbox-driven states (`queued`, `expired`) go away.

**`deployments.created_by` / `approved_by`:** the `Actor` JSON becomes `Administrator { provider, subject, email }` or `Oidc { rule, issuer, subject, claims }`.

**`tenants`:** unchanged.

### Count

40 tables today → **28** after this refactor → **25** after `PLATFORM_MERGE_PLAN.md`.

## API routes

### Removed

| Route | Why |
|---|---|
| `POST /auth/email/start`, `POST /auth/email/verify` | No email codes |
| `POST /auth/passkey/options`, `POST /auth/passkey/verify` | No passkeys |
| `POST /oauth/register` | No third-party clients |
| `GET /oauth/authorize`, `GET /.well-known/oauth-authorization-server`, `GET /.well-known/oauth-protected-resource` | No third-party clients. `mttx` knows the paths |
| `POST /tenants/:tenant/deployments/:version/promote` | Approving activates the deployment |
| `GET /enroll/:session/context`, `POST /enroll/:session` | Merged into `/approvals/:id` |
| `refresh_token` grant on `POST /oauth/token` | No refresh tokens |
| `GET /me`, `GET /auth/session` | Who you are and what you can do come back on `GET /tenants/:tenant` |
| `DELETE /auth/session` | Becomes `DELETE /session` |
| `POST /oauth/revoke` | `DELETE /session` signs out any caller, because a session is its own credential |
| `owner_grant` in the `POST /tenants` response | Creators sign in normally, which reuses their existing session on that server (`OIDC_PLAN.md` §3). Break-glass needs no grant route either (§4) |
| `GET /tenants` | Would evaluate every tenant's access rules. Tenants are reached by URL, `mattrax.yaml` or the Cloud Services dashboard. Operators use the database or Cloud Services |
| `GET /tenants/:tenant/services/outbox/:id`, `POST /tenants/:tenant/services/retry` | No outbox |
| `POST /tenants/:tenant/services/cloud/checkout`, `POST /tenants/:tenant/services/cloud/portal` | Billing happens on mattrax.app |
| `POST /tenants/:tenant/services/link` (user-code flow) | Replaced by the connect flow |
| `/auth/sso/:provider/callback`, `/auth/sso/:provider/acs` | Replaced by one fixed callback and ACS each |
| `POST /tenants/:tenant/enrollments`, `GET /enroll/apple/:token` | No enrollment links. The Apple enrollment page becomes a web UI route behind sign-in |

### Changed or new

| Route | Purpose |
|---|---|
| `DELETE /session` | Sign out, whatever the credential (cookie or DPoP token) |
| `GET /tenants/:tenant` | Also returns who you are (identity provider, email) and your permissions in this tenant |
| `GET /auth/sso/providers?tenant=…` | The tenant's sign-in options, for the login page |
| `GET /auth/sso/start?tenant=…&provider=…` | Starts OIDC or SAML |
| `GET /auth/sso/callback`, `POST /auth/sso/acs` | One OIDC callback and one SAML ACS per server. The provider comes from the signed `state` or `RelayState`. IdPs configure one URL |
| `GET /approvals/:id`, `POST /approvals/:id` | Approve a CLI sign-in or an Android enrollment (replaces `/auth/requests/:id` and `/enroll/:session`) |
| `POST /tenants/:tenant/deployments/:version/approve` | Approves and activates. Approving an earlier deployment rolls back |
| `POST /tenants` | Genesis creation: setup key or admin token, or a completed Cloud Services approval in `cloud` mode |
| `POST /tenants/:tenant/services/connect`, `GET /services/connect/callback` | The connect flow (`TENANT_FLOWS.md`) |
| `POST /tenants/:tenant/apple/apns/requests` | Signs the CSR synchronously and returns it. A Cloud Services failure returns 503 with the user-facing message |
| `GET /health` | Also reports the Cloud Services mode and whether setup is pending |
| `GET` / `POST /enroll/apple/profile` (renamed from `/enroll/apple/:token/profile`) | Apple self-enrollment: the web UI page signs the person in and checks `devices:self-enroll`; the profile carries a single-use SCEP challenge tied to them |
| Every authenticated endpoint | Checks one permission from the caller's roles instead of fixed roles and token scopes |

### Unchanged

- Files and blobs.
- Deployments: create, list, get and config.
- Secrets.
- Devices and device actions.
- `/oauth/token` and `/oauth/device_authorization`.
- `DELETE /tenants/:tenant`, and restore. `GET /tenants/:tenant` also returns the caller's permissions there.
- Apple and Android device protocol routes.

### Count

64 endpoints today (61 in `crates/api` plus the 3 Apple enrollment routes) → **44**.

- 23 removed. 3 added: `DELETE /session`, `POST /tenants/:tenant/services/connect` and `GET /services/connect/callback`.
- Renamed or re-pathed, not counted: the 3 SSO routes, the approval page, and the 2 Apple profile routes.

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
3. **OAuth:** first-party only, DPoP, polling-only CLI, one `/approvals/:id` page. Drop `refresh_tokens`, `oauth_clients` and `oauth_requests`.
4. **Sessions and SSO:** the new `sessions` shape, fixed callback and ACS, and `/session`. Drop `tenant_accounts`, `deployment_accounts` and `tenant_sso_domains`.
5. **Genesis and connect flow:** `POST /tenants` and the `services/connect` routes.
6. **Enrollment through roles:** drop `enrollment_tokens` and `apple_enrollments` and their routes, and add the Apple self-enrollment page.
7. **Remove credentials, mail and the outbox:** `logins`, `passkeys`, `service_outbox` and `apple_scep_challenges`, plus moving `enrollment_sessions` to `ephemeral_values`.
8. **`PLATFORM_MERGE_PLAN.md`.**

## Also decided

- **CI keys are dropped.** `tenant.ci.keys`, `MTTX_KEY`, `mttx ci-key` and `Actor::CiKey` from `CLI_AUTH_DPOP_PLAN.md` are not built. Workload OIDC (`tenant.access` issuer entries) is the only workload mechanism. CI without OIDC runs `mttx auth login` on the runner.
- **`allowed_domains` and the per-provider rules are removed.** `tenant.access` decides everything (`OIDC_PLAN.md` §2a). Removed: `parse_domains`, `domain_matches` and the domain checks in `sso.rs`.
- **`mttx enrollment *` is removed**, along with its API (`OIDC_PLAN.md` §2d).

## Follow-ups

- APNs certificate as configuration as code: https://github.com/mattrax/Mattrax/issues/1115. If accepted, it removes `apple_apns_requests` and two more endpoints.

## Open questions

None.
