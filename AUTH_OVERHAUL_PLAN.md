# Mattrax Auth Overhaul Plan

**Status:** Draft — decisions from 2026-12-17 incorporated (updated with scope/RBAC, DCR, HMR and SAML decisions)  
**Scope:** Replace the custom auth API/flow with a generic OAuth 2.1 authorization server, add a hosted login/OAuth UI, and unify CLI, desktop, web, Android/Windows enrollment and custom clients on standard OAuth.

> All blocking decisions are settled; deferred items are listed in section 5. Approved concepts are recorded in `AGENTS.md`.

---

## 0. Decisions taken (2026-12-17)

| Area | Decision |
| --- | --- |
| Sign-in methods | **Email code + SSO + passkeys.** Administrators can be local database accounts using passkeys + email code, or SSO-backed through a tenant-linked IdP. Users are **only ever SSO'd using SAML** from a tenant-linked IdP. |
| User model | Users are not local Mattrax accounts. They exist only through a tenant-linked IdP SAML identity. Documented in `AGENTS.md`. |
| Enrollment tie choice | Admin chooses after login, on a **separate enrollment screen** (likely the OAuth `redirect_uri` target) that then talks back to the device's MDM webview on Windows/Android. This keeps enrollment policy decoupled from generic OAuth. Eligibility rules for which users may enroll are **deferred**; keep a policy/permission hook. |
| Account/user purpose | Prefer spec-compatible OAuth mechanisms. A namespaced `mattrax_principal=account|user|either` constraint is acceptable alongside scopes and resource indicators; do not hard-code Mattrax policy into the generic OAuth core. (Typo fixed: `mattrax`.) |
| SSO | Per-tenant SSO configured in tenant YAML with `!Secret`, plus email-domain/tenant lookup and a server-env fallback for self-hosted. **SAML 2.0 is required for users** (and supported for SSO-backed admins); OIDC remains supported for tenant IdPs/admins. |
| Client model | **Built-in official clients + CIMD (URL `client_id`) + open DCR (RFC 7591).** Client identity/source is recorded on tokens, grants and audit events so administrators can trace which client was used. CIMD supports private/local metadata URLs via server configuration. |
| CLI/headless flow | **Loopback authorization code + PKCE AND device authorization grant (RFC 8628)** from the start. |
| Tokens & scopes | **Opaque database-backed access tokens.** Build an **RBAC-style permission system for every API endpoint**; group/action permissions are the OAuth scopes. **Hybrid resource binding:** account tokens use the server API resource (tenant access checked per request), enrollment/user tokens are bound to a specific tenant/enrollment session. |
| Rust/Ruse | Use a vetted Rust OAuth 2.1 protocol core behind a thin Mattrax adapter. Add `ruse-static` now; upstream generic OAuth helpers into Ruse only after Mattrax proves the shapes. |
| Legacy auth | **Hard cutover; drop personal API tokens.** Replace `/auth/*` before launch, migrate CLI/Android/Windows; use OAuth refresh/device grants for automation and GitHub OIDC for CI. |
| UI | Move **all of `packages/ui`**; build `apps/mattrax/web` as a trimmed **auth/OAuth-only** Solid 2 CSR + Tailwind 4 app using the same Vite Plus toolchain as `main`. Vite full bundle builds export to disk and are embedded in production. |
| Dev serving | Vite dev server (including its HMR WebSocket) is the browser origin in development, proxying API/OAuth/protocol routes to `mattrax serve`. `mattrax serve` reads built `dist/` from disk in debug and embeds it in production; ETag/caching applies to served assets. |

---

## 1. Goals

- Make OAuth the public authentication/authorization interface for Mattrax.
  - Official clients (web, CLI, desktop, Android/Windows enrollment) use the same flow as third-party clients.
  - Clients obtain scoped tokens from standard OAuth endpoints rather than bespoke Mattrax auth endpoints.
- Support **dynamic clients without prior registration** using a URL `client_id` and a Client ID Metadata Document (CIMD), plus RFC 7591 dynamic client registration and built-in official clients.
- Build an **RBAC-style permission system for all API endpoints**, with group/action permissions as OAuth scopes.
- Support **Mattrax administrators** (local DB accounts using passkeys + email code, or SSO-backed) and **Mattrax users** (SAML SSO-only tenant IdP identities used during enrollment/future user flows) as distinct principals with different capabilities.
- Keep email codes and add passkeys for local administrator accounts; add SAML 2.0 (and OIDC where configured) SSO for users/administrators via tenant YAML.
- Support **hybrid resource binding**: server API tokens for normal account clients and tenant/enrollment-bound tokens for enrollment/user flows.
- Replace Android enrollment's bespoke HTML/HMAC pages with OAuth + a decoupled enrollment verification screen, and avoid adding another custom auth system for Windows enrollment.
- Move login/auth UI to `apps/mattrax/web` using Solid v2 + Tailwind while keeping all shared components in `packages/ui`.
- Serve the web UI from the Rust server: filesystem in development, embedded in production, with correct ETag/cache headers via reusable Ruse helpers.

### Non-goals (for this pass)

- Rebuilding the full Mattrax dashboard in `apps/mattrax/web`; that app contains only login, passkey setup, OAuth consent/device-flow, enrollment and error screens.
- Replacing GitHub Actions OIDC for CI.
- Full user directory/SCIM sync and enrollment eligibility rules for users (deferred; keep a policy/permission hook).
- Keeping compatibility shims for the old auth endpoints or personal API tokens.

---

## 2. Current State (what exists today)

### 2.1 API auth today

Defined in `crates/api/src/lib.rs` and implemented in `crates/api-backend/src/`:

- Email-code login:
  - `POST /auth/login` → `202 { login_id, expires_at }`; sends a six-digit code.
  - `POST /auth/login/{login_id}/verify` → `201 NewSession` with access + refresh tokens.
- Session tokens:
  - `POST /auth/refresh` rotates refresh tokens and detects reuse.
  - `POST /auth/logout` revokes the session by refresh token.
  - `GET /auth/session` returns the account and token metadata.
- Personal tokens:
  - `GET/POST /auth/tokens`, `DELETE /auth/tokens/{id}`.
- Caller resolution in `crates/api-backend/src/auth.rs`:
  - `authenticate_account` accepts opaque `mttx_at_*` access tokens or `mttx_pt_*` personal tokens.
  - `authenticate_tenant` accepts account tokens + `tenant_accounts` membership, or GitHub Actions OIDC JWTs.
  - `authenticate_admin` checks the server admin token.
- Storage in `crates/depot-*/migrations/0001_init.sql`:
  - `logins`, `sessions`, `refresh_tokens`, `api_tokens`, `tenant_accounts`, `deployment_accounts`.
- The Android enrollment HTML pages in `crates/api-backend/src/android_pages.rs` duplicate the email-code flow and use an HMAC `approval_token` bound to the enrollment session/state. `management.rs` already has PKCE-like device binding and browser approval for enrollment sessions.
- There are no passkeys/WebAuthn tables or endpoints, no browser cookie session and no OAuth protocol surface yet.

### 2.2 Existing UI on `main`

`https://e.mattrax.app/login` is implemented in `main` at `apps/web/src/routes/login.tsx` (and `verify-email.tsx`):

- Solid v2 (`solid-js@2`, `@solidjs/web`, `@solidjs/router@2`), Tailwind v4, Vite Plus, shared `packages/ui`.
- `packages/ui` contains the Mattrax design system: tokens in `src/styles.css`, primitives like Button, Input, Card, Alert, Spinner, icons, etc., built on `@ui-sdk/core` + `@ui-sdk/solid`.
- The existing login screen is email-first + passkey/SSO, with a centered `max-w-sm` layout and brand logo. Passkey UI and flows can be ported and adapted.

### 2.3 Static serving today

- `apps/mattrax/src/commands/serve.rs` has a hardcoded `favicon.ico` endpoint (embedded with `include_bytes!`).
- Ruse already has ETag/conditional-GET logic for generated docs in `ruse-openapi` (`conditional.rs`, `ui.rs`), but no general static-asset helper.
- There is no frontend build or pnpm workspace in the Rust codebase yet.

---

## 3. Target Architecture

### 3.1 Roles and vocabulary

| Term | Meaning |
| --- | --- |
| **Authorization server (AS)** | The Mattrax server's OAuth endpoints, hosted login UI and consent/approval screens. |
| **Resource server** | The Mattrax HTTP API under `/api/v1` (validates bearer access tokens). |
| **OAuth client** | Anything obtaining tokens: official web/CLI/desktop/Android/Windows apps and third-party clients. |
| **Mattrax account** | A tenant administrator listed in `accounts:`. Authenticates via tenant-linked SSO **or** a local DB account with passkeys + email sign-in code. Can administer tenants and approve/promote deployments. |
| **Mattrax user** | A person managed by a tenant. Authenticates **only** via SSO from a tenant-linked IdP; never has local credentials. Used during enrollment/future user flows. Must never get admin capabilities. |
| **Principal type** | `account` or `user`; carried in authorization grant/token and enforced by the resource server. |
| **CIMD** | Client ID Metadata Document: a JSON document at an HTTPS URL used directly as `client_id` (IETF draft `draft-ietf-oauth-client-id-metadata-document`, not yet an RFC as of late 2026). |

### 3.2 Protocol surface

Implement **OAuth 2.1 profile** semantics (authorization code + mandatory PKCE S256, no implicit/ROPC, exact redirect URI matching, rotating refresh tokens), exposing standard OAuth endpoints:

| Endpoint | Purpose |
| --- | --- |
| `GET /.well-known/oauth-authorization-server` | RFC 8414 metadata: issuer, endpoints, `response_types_supported: ["code"]`, `grant_types_supported`, `code_challenge_methods_supported: ["S256"]`, `token_endpoint_auth_methods_supported`, `scopes_supported`, `client_id_metadata_document_supported: true`, `registration_endpoint`. |
| `GET /.well-known/oauth-protected-resource` | RFC 9728 metadata for `/api/v1`; send `WWW-Authenticate: Bearer resource_metadata="..."` on 401. |
| `GET /oauth/authorize` | Validates client, redirect URI, response type, PKCE, scopes, resource and Mattrax parameters. Creates a pending authorization request and sends the browser to the SPA login/consent screens. Returns OAuth errors only to a validated redirect URI. |
| `POST /oauth/token` | Form-encoded token endpoint. Supports `authorization_code` + PKCE, `refresh_token` rotation and `urn:ietf:params:oauth:grant-type:device_code`. |
| `POST /oauth/revoke` | RFC 7009 revocation, ownership-checked, idempotent. |
| `POST /oauth/introspect` | RFC 7662; useful for any future resource server/client validation. |
| `POST /oauth/device_authorization` | RFC 8628 device grant for CLI/SSH/headless clients. |
| `POST /oauth/register` | RFC 7591 dynamic client registration (public clients, rate-limited and policy-controlled). Also optionally RFC 7592 client configuration read/update if needed. |

Bearer token handling in `/api/v1` stays opaque-token based; token records gain `client_id`, `principal_type`, `scopes`, `resource`, and grant/session family metadata.

#### Client identification: built-in + CIMD + DCR

- **Built-in official clients**: static IDs and policies seeded in the server binary for Mattrax web, CLI, desktop, Android and Windows enrollment. These work on self-hosted servers without depending on `mattrax.app` being reachable, and allow loopback redirects with ephemeral ports per RFC 8252.
- **URL `client_id` / CIMD** for custom clients: the authorization server fetches and validates the metadata document on first use, then caches it:
  - HTTPS only, userinfo/fragment forbidden, path required, optional port; exact string comparison of `client_id` with the fetched URL (no normalization).
  - Fetch: short timeout, no redirects, size cap, JSON content-type, validate required fields and redirect URIs.
  - SSRF protection: resolve DNS and reject loopback/private/link-local/metadata addresses by default; pin/validate resolved address; re-check on revalidation. Private/local metadata URLs are allowed when the server is explicitly configured to permit them (self-hosted/dev).
  - Cache with ETag/TTL; revalidate before relying on changed redirect URIs; snapshot metadata used for consent/audit.
  - Metadata: `client_id`, `client_name`, `client_uri`, `logo_uri`, `redirect_uris`, `grant_types`, `response_types`, `token_endpoint_auth_method`, `scope`.
- **Dynamic Client Registration (RFC 7591)**:
  - `POST /oauth/register` is enabled and open: creates a stored public client with a generated `client_id`; validate exact redirect URIs, forbid dangerous schemes except native custom schemes/loopback HTTP, rate-limit by IP and cap registrations to limit abuse.
  - Confidential clients can be deferred; public clients with PKCE are the primary target. Store client metadata in `oauth_clients` (separate from CIMD cache).
  - Every token, grant and authorization request records the client id plus a metadata snapshot and source (`built-in`, `cimd`, `dcr`); audit events include the client so administrators can trace which client obtained or used a token. Admin visibility/revocation of clients and grants can build on this.

#### Authorization request parameters and Mattrax-specific purpose

Standard parameters: `response_type=code`, `client_id`, `redirect_uri`, `scope`, `state`, `code_challenge`, `code_challenge_method=S256`, optionally `resource` (RFC 8707), `login_hint`, `prompt`.

Mattrax needs to distinguish whether auth is for an **account** or a **user**:

- Prefer standard OAuth where possible:
  - Keep standard `scope` for permissions.
  - Use RFC 8707 `resource` for audience/tenant binding.
  - Use RFC 9396 `authorization_details` if structured principal/tenant/enrollment details fit cleanly.
  - Where SDK/client compatibility needs a simple parameter, accept a namespaced `mattrax_principal=account|user|either` (spelled `mattrax`) as an extension.
- Default: `account` for normal API clients. CLI/dashboard/built-in official clients are restricted to `account`.
- Enrollment accepts either principal type depending on enrollment mode; the server rejects requests not allowed by client/scope policy and shows the resulting principal type on the consent/verification screen.
- Tokens always carry `principal_type`; admin API guards require `account` and `tenant_accounts` membership (except explicitly user-scoped endpoints).
- **Hybrid resource binding:** normal account/dashboard/CLI tokens use the server API resource (`https://<server>/api/v1`) and the API keeps checking `tenant_accounts` per request so one login works across accessible tenants. Enrollment and user tokens are narrowed to the specific tenant/enrollment-session resource.

#### RBAC, permissions and scopes

- Build a general RBAC-style permission system covering **every** `/api/v1` endpoint; unmapped endpoints fail closed.
- Permission identifiers are group/action scopes, e.g. `account:read`, `tenants:read`, `deployments:read`, `deployments:write`, `deployments:approve`, `deployments:promote`, `secrets:read`, `secrets:write`, `files:read`, `files:write`, `devices:read`, `devices:manage`, `enrollments:create`, `enrollments:authorize`, plus `offline_access` for refresh tokens.
- Initial roles:
  - **Administrator / account** roles per tenant grant the permissions needed for tenant administration; approve/promote and account/tenant management remain account-only.
  - **User / enrollment** roles grant only enrollment/user-scoped permissions and never admin permissions.
  - Keep role → permission mappings extensible so finer-grained roles can be added later without changing OAuth scope names.
- OAuth scopes use these permission names. Effective token access is the intersection of tenant membership + role permissions + requested/granted scopes + principal type/resource binding. Consent screens and clients display scopes in human terms.
- Define and test an explicit endpoint → required permission mapping for every route.

#### Authorization-server UI endpoints

The SPA needs a small cookie-authenticated JSON API internal to the AS, not the public client API:

- Account sign-in: email code start/verify/resend; passkey WebAuthn begin/finish (login + registration); SSO start/callback; set/read/clear AS browser session cookie; logout.
- Authorization request context: sanitized client metadata, scopes, tenant, principal options and enrollment details for a pending request.
- Authorization decision: approve/deny and return the redirect target; CSRF-protected.
- Device-flow user-code approval.
- Enrollment-specific endpoint(s) for the separate enrollment screen (tie-to-user vs tenant, device approval) if not already covered by the enrollment session API.

The old public auth endpoints (`/auth/login`, `/auth/login/{id}/verify`, `/auth/refresh`, `/auth/logout`, `/auth/session`, `/auth/tokens`) are removed/replaced by OAuth endpoints plus a resource endpoint such as `GET /api/v1/me` for current identity/token info. Personal API tokens are dropped.

### 3.3 Login and OAuth verification screens

Port the visual style from `main`'s login page into `apps/mattrax/web` and add the screens required by the new flow:

- **`/login`** — email-first entry, brand logo, accessible errors. Resolves what kind of identity the email/tenant context refers to:
  - **Local Mattrax administrator account:** passkey sign-in (including conditional/discoverable UI from `main`) or email six-digit code.
  - **SSO-backed administrator or user:** redirect/show tenant-linked IdP. SSO-backed administrators use the tenant IdP; users **only** authenticate via SAML SSO and never get email-code/passkey login.
  - **SSO provider selection** if domain/tenant context is ambiguous.
- **Email code verification** — six-digit code input, resend, attempts-left/expired errors, `autocomplete="one-time-code"`.
- **Passkey setup/manage** — post-login registration of a passkey for local administrator accounts (and passkey list/remove if included in auth screens); copy relevant pieces from `main`'s auth UI without porting dashboard pages.
- **SSO redirect/error** — “Redirecting to …” state with retry/change-email recovery.
- **OAuth consent/verification screen** — client name, logo/URI, redirect host, requested scopes in human terms, principal type, tenant/resource context, warnings for unverified/CIMD/DCR clients; Approve/Deny. Show signed-in identity; use POST/CSRF for the decision.
- **Enrollment verification screen** — separate page at the enrollment authorization `redirect_uri` (not part of the generic OAuth protocol): tenant branding/name, device platform/mode, CSR/key fingerprint, signed-in identity, and admin choice to tie enrollment to the tenant or a specific user. On decision it talks back to the device's MDM webview/callback (Android `mattrax://enroll/callback`, Windows equivalent) so enrollment is decoupled from OAuth. This replaces `android_pages.rs` and becomes the shared pattern for Windows.
- **Device-flow approval** — user-code entry/approval for RFC 8628.
- **Error page** — invalid/expired authorization request; never redirect to an unvalidated `redirect_uri`.
- **Logout / session-expired** page.

### 3.4 Enrollment redesign

Current: device discovers tenant via `/.well-known/mattrax-android-enrollment?domain=...`, starts an enrollment session, gets an HTML authorization URL, and the browser performs email login + approval + a custom `mattrax://enroll/callback?...&code=...` with an HMAC code.

Proposed:

1. Keep the device/management enrollment start and completion protocol (CSR/PKCE/state, device certificate issuance) largely intact, because it is device management protocol, not user auth.
2. Start response returns an OAuth authorization URL for a built-in enrollment client:
   - `response_type=code`, `client_id`, PKCE S256, `state`, `scope=enrollment:authorize`, enrollment-session binding, and principal constraint allowing account or user as appropriate.
   - The server validates the enrollment session/state/tenant before creating the pending authorization request.
3. OAuth authenticates the person:
   - Administrators use passkey, email code or SSO as configured.
   - Users authenticate only through the tenant-linked IdP using SAML SSO. Who may enroll is deferred; keep a permission/policy hook.
   - The OAuth `redirect_uri` points at the dedicated enrollment verification screen, which completes the OAuth handshake and then owns the Mattrax-specific enrollment UX. Generic OAuth stays unaware of tie-to-user/tenant choice.
4. On the enrollment screen, an administrator chooses tenant-owned enrollment or assigning to a specific user; a user enrollment ties to themselves. The screen talks back to the device's MDM webview/callback (Android/Windows) so the device can complete the existing enrollment completion protocol. The server records enrollment approver/principal and optional assigned user atomically.
5. The custom HTML pages, HMAC approval tokens and duplicated email-code flow in `android_pages.rs` are removed. Update `crates/android-dm-engine` / Android app callback handling, and reuse the enrollment screen/callback pattern for Windows.

Device/user association needs a minimal data model: enrollment session and resulting device need an optional assigned user identifier (IdP subject/email) and a recorded authorization principal/approver.

### 3.5 SSO design and YAML viability

SSO fits in tenant YAML, with these design rules:

- Add a schema block (e.g. `tenant.identity.saml` / `tenant.identity.oidc` / `tenant.sso.providers`) supporting provider id/name, protocol, IdP metadata/certificates/issuer/client id/client secret as `!Secret` (already supported by `Text::Secret`), scopes/attributes, allowed email domains, display name, optional group/claim mapping.
- **Administrators:** local database accounts are the default (passkeys + email code). An administrator may also be linked to a tenant SSO provider (OIDC or SAML) and authenticate through it; verify returned email/claims against `accounts:` / account record; SSO never grants admin by itself.
- **Users:** users are only ever authenticated via **SAML 2.0** from a tenant-linked IdP. They have no local passkey/email-code credentials. For enrollment the tenant is known from the enrollment session; the IdP proves identity. **Who may enroll** (domain/group/claim restrictions) is deferred — keep a permission/policy hook rather than hard-coding a rule.
- **Discovery:** use email domain → tenant/provider lookup, plus tenant hints from enrollment/authorization requests. Extract/index provider summaries and allowed domains into DB tables on deployment promotion instead of scanning all active configs at login. Multiple tenants sharing a domain need tenant context or a picker; avoid email enumeration.
- **Bootstrap/fallback:** config only applies after a deployment is approved/promoted. Local administrator email code/admin token remains the bootstrap path if SSO is misconfigured.
- **Self-hosted fallback:** server-level SSO env/global config support for single-tenant self-hosting before/without tenant config.
- **Protocols:**
  - **SAML 2.0** for user SSO (and SSO-backed administrators as configured): SP metadata/ACS endpoints, signed assertion validation with XML signature-wrapping defenses, issuer/audience/recipient/time checks, certificate rotation, NameID/email/attribute mapping; store stable tenant+IdP+NameID identity plus email for user identity/device assignment.
  - **OIDC** where configured (admin/tenant IdP support retained from earlier decision): authorization code + PKCE/state/nonce, ID-token signature/issuer/audience/expiry validation with cached JWKS, `email_verified` handling.

### 3.6 Web UI and pnpm monorepo

Layout at repo root (alongside the Cargo workspace):

```
pnpm-workspace.yaml        # packages: packages/*, apps/mattrax/web
package.json
packages/ui/               # full packages/ui moved from main, Solid v2 + Tailwind v4 design system
apps/mattrax/web/          # trimmed Vite CSR app: auth/OAuth/enrollment screens only
  index.html
  vite.config.ts
  tsconfig.json
  public/
    favicon.ico            # moved from apps/mattrax/assets/favicon.ico
    assets/brand/...       # brand logos/fonts used by login UI
  src/
    main.tsx
    app.tsx
    app.css
    routes/...             # login, passkey, code, consent, enrollment, device, error, logout
```

- Move **all of `packages/ui`** from `main` as the shared component library (tokens in `styles.css`, all components, `INDEX.md`, exports). Keep dependencies needed by that package (`@ui-sdk/core`, `@ui-sdk/solid`, `class-variance-authority`, `clsx`, `tailwind-merge`, Solid/Tailwind dev deps).
- Trim `apps/mattrax/web` to only auth/OAuth screens: login (email, passkeys, SSO), passkey registration/management, email code verification, OAuth consent, device-flow approval, enrollment verification, error/logout pages. Do not port the dashboard, landing page, policy designer, etc.
- Use the same tested versions from `main`'s catalog: Solid 2, `@solidjs/web`, `@solidjs/router` 2, `@solidjs/vite-plugin`, Tailwind v4 + `@tailwindcss/vite`, `tw-animate-css`, Geist variable font, Vite Plus (`vp`). CSR only: no SSR server/Cloudflare plugin; Vite builds static HTML/JS/CSS with hashed assets under `assets/`.
- **Full bundled build:** configure and verify Vite's full bundled production build exports to disk at `apps/mattrax/web/dist` (`index.html`, hashed `assets/*`, public files) for embedding/serving by Rust.
- **Dev HMR:** keep the Vite dev server and its HMR WebSocket in development. The Vite dev server is the browser origin and proxies API/OAuth/protocol routes to `mattrax serve`; this preserves HMR without Ruse proxying WebSocket upgrades. (If single-origin dev through `mattrax serve` is wanted later, a dev-only proxy including WebSocket upgrade can be added.)
- App CSS imports `tailwindcss`, `@mattrax/ui/styles.css`, and registers `@source` for `packages/ui/src`. Brand lockups and font files go into `apps/mattrax/web/public/`.

### 3.7 Ruse static assets, embedding and caching

Add a reusable static-asset facility to Ruse (likely a new `ruse-static` crate or `ruse` module) and a small integration in `apps/mattrax`:

- **Asset source abstraction:**
  - Development (filesystem fallback/integration): read the built `apps/mattrax/web/dist` from local filesystem on request/startup, so `cargo run` + web build works without recompiling Rust.
  - Production: embed built `dist/` into the binary at compile time (generated manifest / `include_bytes!`); release build fails clearly if web output is missing.
  - Dev HMR uses the Vite dev server directly as the browser origin (not `ruse-static`); its WebSocket stays on Vite while API/OAuth/protocol calls proxy to `mattrax serve`.
- **Serving behavior:**
  - GET/HEAD, correct MIME types, traversal protection, index files, SPA fallback to `index.html` for non-API/non-protocol GET routes (never swallowing API 404s).
  - Strong ETag from content (SHA-256/xxhash); `If-None-Match` (weak/list/`*`) → `304 Not Modified` with matching ETag; ETag on HTML and static files.
  - Configurable cache policy:
    - HTML/SPA fallback: `Cache-Control: no-cache` (revalidate via ETag) so deploys are picked up immediately.
    - Vite hashed assets (`/assets/*`): `public, max-age=31536000, immutable`.
    - Other public files (favicon, brand, fonts): ETag + sensible revalidation/moderate max-age.
  - Tests for ETag/304/cache headers/SPA fallback/traversal.
- Share/refactor the existing conditional-GET helper from `ruse-openapi` so docs pages and static assets don't duplicate ETag logic.
- Remove the hardcoded favicon handler/bytes from `serve.rs`; serve `favicon.ico` from Vite `public/` through the static handler.
- Dev workflow: Vite dev server (with HMR WebSocket) is the primary browser origin; it proxies server routes to `mattrax serve`. `mattrax serve` reads filesystem `web/dist` in debug for built/embedded parity and embeds it in release. Root `/` redirects to the login UI (docs remain at `/api/docs`).

### 3.8 Rust crate / Ruse OAuth helpers

**Use a vetted OAuth 2.1 protocol crate behind a thin Mattrax adapter rather than hand-rolling security-critical protocol validation.**

- Candidates: `oauth-as` (OAuth 2.1 core, PKCE, device flow, rotation, metadata, CIMD validation, introspection/revocation, optional JWT; MIT/Apache), `grantry` (protocol building blocks, CIMD, MPL-2.0 — check AGPL compatibility), `oauth-provider` (MCP/CIMD-focused, Apache-2.0, newer). Evaluate API fit, maintenance, license and whether to use only protocol types/validation rather than their HTTP adapters.
- Keep Mattrax-specific pieces in `mttx-api-backend` / a new `mttx-oauth` crate: storage implementation over `mttx-depot`, email-code/passkey/SSO login, browser sessions, consent, principal/tenant policy, enrollment integration, RBAC permission enforcement, DCR/client audit.
- Ruse helpers:
  - `ruse-static`: assets/ETag/caching/embedding (above).
  - Later/thin `ruse-oauth`: RFC 8414 metadata endpoint, OAuth error/redirect response shapes, form-encoded token request parsing, PKCE helpers, `WWW-Authenticate` resource metadata, CIMD validation/fetch hooks. Start inside Mattrax and upstream once proven; don't build a generic full OAuth framework in Ruse prematurely.
- Define Ruse endpoints/OpenAPI types for the resource API; protocol endpoints follow OAuth wire formats (form-encoded, standard metadata JSON).

### 3.9 Data model sketch

Adapt/extend existing tables rather than retaining parallel auth systems:

- `browser_sessions`: AS cookie session (id hash, identity, principal type, created/expires/revoked; optional UA/IP); separate from OAuth grants.
- `accounts` / account auth metadata for local administrator DB accounts (email, passkey credentials, account auth mode) and SSO-linked admin identity mapping if needed; existing `tenant_accounts` remains tenant access.
- `passkey_credentials` + `webauthn_challenges`: WebAuthn credential records (credential id, public key, counter, transports, aaguid, name, created/last used) and short-lived challenges.
- `oauth_clients`: DCR-registered clients (client id, metadata, redirect URIs, created/updated) plus source/audit snapshot on tokens/grants; built-in clients are code constants; CIMD metadata cache separate/in-memory or table with ETag/TTL.
- **RBAC:** roles/permissions and tenant role assignments (or code-defined initial administrator/user roles); endpoint → required permission map enforced by API guards.
- **Audit log:** records actor, principal type, client id + metadata snapshot/source, scopes/resource and action/result so administrators can trace every client/auth event.
- `oauth_authorization_requests`: pending validated request (opaque ID, client id + metadata snapshot, redirect URI, scopes, resource/tenant, principal constraint, PKCE challenge, state, enrollment session id, browser session, expiry, decision).
- `oauth_authorization_codes`: hashed single-use code + binding fields + grant id; short TTL (~60s); replay detection.
- `oauth_grants` / adapted `sessions`: `client_id`, subject identity, `principal_type`, scopes, resource, created/expires/revoked.
- `oauth_refresh_tokens`: grant id, rotation, reuse detection (preserve existing behavior).
- `oauth_access_tokens` or extend `api_tokens`: hashed token, grant id, client id, principal type, scopes, resource, expiry, last_used.
- `oauth_device_codes`: device flow user code/device code hashes, status, intervals, expiry.
- `oauth_consents` (optional/recommended): client + subject + scopes/principal consent memory; admin/client revocation.
- User identities from tenant SSO (tenant id, provider id, SAML NameID/issuer, email, display name optionally) and device/enrollment assignment (optional assigned user identifier).
- Enrollment sessions/devices: authorization principal/approver; remove deterministic browser-code reliance once OAuth completion is in place.
- Identity providers/domains lookup tables indexed from active deployments.
- Migrations for both SQLite and MySQL plus depot conformance coverage.

### 3.10 Security requirements

- PKCE S256 mandatory for all authorization code clients; reject `plain`; exact redirect URI matching (except RFC 8252 loopback port rule); single-use codes; `state` echoed; `iss` in authorization responses (RFC 9207).
- WebAuthn/passkeys: strict RP ID/origin checks, single-use challenges, user verification as configured, credential counter handling, rate limits, secure cookie session; passkey registration requires authenticated local account.
- CIMD SSRF protections/caching/validation (private/local metadata only with explicit server config); open DCR validation/rate limits/caps and client tracking in audit/tokens; never trust `logo_uri`/links as safe HTML; sanitize/validate URLs.
- Refresh token rotation with reuse revocation of whole grant; hash all tokens/codes/secrets in storage; access token lifetime ~15m, refresh rotation/absolute session expiry.
- Browser cookie session separate from OAuth tokens; `HttpOnly`, `Secure`, `SameSite=Lax/Strict`, CSRF token on consent/decision forms; `Cache-Control: no-store` on token responses/sensitive pages; no tokens in URLs/logs/referrers.
- RBAC enforcement on every API route with fail-closed unmapped endpoints; token access = role permissions ∩ granted scopes ∩ tenant membership/resource/principal policy. Account-only guards for admin/approve/promote; user tokens limited to enrollment/user-scoped endpoints; tenant access checks remain server-side.
- Rate limiting on email sends, login verification, WebAuthn, token/device endpoints, registration and CIMD fetches; avoid account enumeration.
- Headers for auth SPA: CSP, `frame-ancestors 'none'`/X-Frame-Options (consider Android/Windows WebView needs), referrer policy, nosniff.
- Consent screen distinguishes built-in clients, CIMD clients and DCR clients; warn about untrusted URL clients/lookalike names and show exact redirect origin.
- Device flow: user-code entropy/expiry, rate-limited verification, CSRF on approval form.
- Audit events for login, passkey add/remove, consent, token issuance/revocation, enrollment approval, including client identity/source on every event.
- SSO: SAML 2.0 signature/assertion validation with XML signature-wrapping defenses, issuer/audience/recipient/time checks, certificate rotation; OIDC state/nonce/PKCE and strict issuer/audience/expiry validation where used; never trust mutable email alone for admin unless verified against config; local administrator email-code/admin-token bootstrap fallback.
- Users are always SAML SSO'd from a tenant-linked IdP; never allow local credentials for users.

---

## 4. Implementation Phases

1. **Concepts & foundations:** update `AGENTS.md` (accounts/users done; add approved concepts as implementation lands), add pnpm workspace, move full `packages/ui`, scaffold trimmed `apps/mattrax/web` (Solid 2 CSR + Tailwind 4 + Vite Plus), configure Vite full bundle to export `dist/` and dev server HMR with API proxy, add `ruse-static` with ETag/caching/embedding, move favicon, wire `serve.rs`. Can land before/alongside OAuth.
2. **OAuth core + RBAC:** choose protocol crate, add schema/migrations, implement metadata, built-in/CIMD/DCR clients with client tracking, CIMD fetch/cache/validation (including configured private URLs), authorize/token/revoke/introspect/device endpoints, RBAC permission map and scope names, hybrid resource binding, token validation in `auth.rs`, tests (PKCE, redirect, CIMD SSRF, DCR, device flow, rotation/replay, revocation, RBAC coverage).
3. **Login/consent UI + email code + passkeys:** AS browser session cookie, email code start/verify, WebAuthn passkey registration/login for local administrators, login/code/consent/device/error/logout screens; authorization request context/decision endpoints; wire end-to-end.
4. **CLI/client migration:** update `mttx-client` credential storage and `mttx auth login/status/logout` to loopback OAuth + device flow; update `mttx init`; remove personal token support; hard cutover old `/auth/*` endpoints; update docs/OpenAPI.
5. **Enrollment:** share OAuth flow + separate enrollment verification screen in `redirect_uri` that talks back to Android/Windows MDM webview/callback; update Android engine/app and Windows as applicable; remove `android_pages.rs` HTML/HMAC pages; implement administrator/user tie selection and device assignment; defer user eligibility policy behind a hook.
6. **SSO:** add SAML 2.0 and OIDC schema/secret support in tenant config, server-env fallback, domain/tenant discovery, IdP login callbacks, local-vs-SSO administrator resolution, SAML-only user identity for enrollment, error/fallback UX, tests with mock SAML and OIDC providers.
7. **Hardening/cleanup:** token/session lifetimes, rate limits, audit with client tracing, CSP/headers, docs, remove obsolete endpoints/mailer duplication, verify ETags/caching and full-bundle/HMR workflows.

---

## 5. Deferred / Future Items

All decisions needed for this overhaul are settled. Deliberately deferred:

- **User enrollment eligibility:** who may enroll a device after authenticating with the tenant SAML IdP (domain/group/claim rules) will be defined later; keep a permission/policy hook.
- **Fine-grained RBAC roles:** start with administrator/account and user/enrollment role mappings; add configurable/finer roles later without changing group/action scope names.
- **SAML/OIDC provider presets/UI:** schema and server support first; configuration UI/presets can come later.
- **Confidential OAuth clients:** public clients + PKCE first; confidential client auth can be added later.
- **Admin client/audit UI:** tokens/audit store client identity and source now; a future dashboard can surface tracing/revocation.

---

## 6. Implementation Defaults Summary

- Vite full bundle exports to `apps/mattrax/web/dist`; embedded in release, filesystem-served in debug; HMR via Vite dev server with API proxy to `mattrax serve`; `/` redirects to login UI.
- Built-in official clients + CIMD (private/local metadata URLs allowed by config) + open rate-limited DCR; client identity/source captured on tokens/grants/audit.
- Opaque tokens; RBAC group/action scopes on every endpoint; hybrid resource binding (server API for account tokens, tenant/enrollment resource for enrollment/user tokens).
- Administrators: local DB accounts (passkeys + email code) or SSO-backed via tenant IdP; users: SAML 2.0 SSO only.
- Hard cutover old auth endpoints and drop personal API tokens; CLI uses loopback PKCE + device grant; CI continues using GitHub OIDC.
