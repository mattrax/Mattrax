# Mattrax Auth Overhaul Plan

**Status:** Draft. Revised 2026-12-17 after a simplification audit.
**Scope:** Replace the custom auth API with a standard OAuth 2.1 authorization server, add a hosted login/consent UI, and move CLI, desktop, web and custom clients onto OAuth. Android/Windows enrollment uses the same sign-in but not OAuth tokens.

Work is split into two parts that ship independently:

- **Part A: Ruse static assets and UI foundations.** pnpm workspace, `packages/ui`, the `apps/mattrax/web` app with the important login UI ported, and `ruse-static`. No auth behaviour changes.
- **Part B: Auth.** OAuth, RBAC, login methods, enrollment, SSO and the hard cutover.

---

## 0. Decisions

| Area | Decision |
| --- | --- |
| Sign-in methods | **Email code, passkeys and SSO.** Accounts sign in with passkeys, email code or a tenant-linked IdP. Users sign in **only** with SAML from a tenant-linked IdP. |
| User model | Users are not local Mattrax accounts. They exist only as a tenant IdP SAML identity. Documented in `AGENTS.md`. |
| Who gets tokens | **Only accounts get OAuth tokens.** Users never hold tokens in this pass. Enrollment approval is an authorization-server page that uses the browser session, not an OAuth client. There is no principal-type parameter, no `authorization_details` and no tenant- or enrollment-bound tokens. |
| Enrollment | The device's enrollment start returns a URL to `/enroll/{session}` on the authorization server. The person signs in (account: passkey/email code/SSO; user: SAML), then approves on a dedicated enrollment screen that redirects back to the device's MDM webview/callback. Eligibility rules for which users may enroll are **deferred**; keep a policy hook. |
| SSO | Per-tenant SSO in tenant YAML with `!Secret`, plus a server-env fallback for self-hosted. **SAML 2.0 is required for users** and supported for accounts. OIDC is supported for accounts. An SSO login only grants access to tenants that trust the issuing IdP (see 3.5). |
| Client model | **Built-in official clients, CIMD (URL `client_id`) and open DCR (RFC 7591).** The client is recorded on the session/grant so administrators can trace which client was used. CIMD documents are cached in memory with a short TTL; private/local metadata URLs are allowed only by server setting. |
| CLI/headless flow | **Loopback authorization code + PKCE and the device authorization grant (RFC 8628)** from the start. |
| Tokens & scopes | **Opaque, database-backed access tokens** for the server API (`/api/v1`). **RBAC with full group:action scopes on every API endpoint.** The required scope is declared on the endpoint definition and is mandatory, so unmapped endpoints cannot compile. Tenant membership is checked per request. |
| Rust/Ruse | Use a vetted Rust OAuth 2.1 protocol crate behind a thin Mattrax adapter. Ruse gains `ruse-static` (Part A) and per-endpoint security/scope requirements (Part B, see 3.8). |
| Legacy auth | **Hard cutover; drop personal API tokens.** Replace `/auth/*`, migrate CLI/Android/Windows. Automation uses OAuth refresh/device grants; CI keeps GitHub Actions OIDC. Admin-mode `createTenant` returns an OAuth grant for the owner instead of a personal token. |
| UI | Move **all of `packages/ui`**. Build `apps/mattrax/web` as an auth-only Solid 2 CSR + Tailwind 4 app on the same Vite Plus toolchain as `main`. The production build is exported to disk and embedded in the binary. |
| Dev serving | The Vite dev server (with its HMR WebSocket) is the browser origin in development and proxies API/OAuth/protocol routes to `mattrax serve`. `mattrax serve` reads built `dist/` from disk in debug builds and embeds it in release builds, with ETag/caching on served assets. |

---

## 1. Goals

- OAuth is the public authentication/authorization interface for Mattrax. Official clients (web, CLI, desktop) use the same flow as third-party clients.
- Support dynamic clients without prior registration through CIMD, plus RFC 7591 dynamic client registration and built-in official clients.
- RBAC on every API endpoint, with group:action permissions as OAuth scopes, declared where the endpoint is defined.
- Accounts (passkeys, email code or SSO) and users (SAML only) are distinct; users can never reach admin capabilities.
- Replace Android enrollment's bespoke HTML/HMAC pages with the shared sign-in and one enrollment screen, reused for Windows.
- Move the login UI to `apps/mattrax/web` (Solid 2 + Tailwind 4) with shared components in `packages/ui`.
- Serve the web UI from the Rust server with correct ETag/cache headers through reusable Ruse helpers.

### Non-goals (for this pass)

- Rebuilding the dashboard in `apps/mattrax/web`. It contains only login, passkey registration, consent, device-flow, enrollment and error screens.
- Replacing GitHub Actions OIDC for CI.
- Tokens for users, user directory/SCIM sync and user enrollment eligibility rules.
- Compatibility shims for the old auth endpoints or personal API tokens.

---

## 2. Current State

### 2.1 API auth today

Defined in `crates/api/src/lib.rs` and implemented in `crates/api-backend/src/`:

- Email-code login: `POST /auth/login` → `202 { login_id, expires_at }`; `POST /auth/login/{login_id}/verify` → `201 NewSession`.
- Sessions: `POST /auth/refresh` (rotation with reuse detection), `POST /auth/logout`, `GET /auth/session`.
- Personal tokens: `GET/POST /auth/tokens`, `DELETE /auth/tokens/{id}`. Admin-mode `createTenant` returns an `owner_token` personal token.
- Caller resolution in `crates/api-backend/src/auth.rs`: `authenticate_account` (access or personal token), `authenticate_tenant` (account token + `tenant_accounts`, or GitHub Actions OIDC), `authenticate_admin` (server admin token).
- Storage in `crates/depot-*/migrations/0001_init.sql`: `logins`, `sessions`, `refresh_tokens`, `api_tokens`, `tenant_accounts`, `deployment_accounts`. Accounts have no table of their own; they are emails from active configuration.
- `crates/api-backend/src/android_pages.rs` duplicates the email-code flow and uses an HMAC `approval_token`. `management.rs` already binds the device to the enrollment session with PKCE-like state and browser approval.
- No passkeys, browser cookie session or OAuth surface yet.

### 2.2 Existing UI on `main`

`apps/web/src/routes/login.tsx` (and `verify-email.tsx`) on `main`: Solid 2, Tailwind 4, Vite Plus and the shared `packages/ui` design system (`@ui-sdk/core` + `@ui-sdk/solid`). Email-first login with passkey/SSO in a centered `max-w-sm` layout.

### 2.3 Static serving today

`apps/mattrax/src/commands/serve.rs` serves a hardcoded `favicon.ico`. `ruse-openapi` has ETag/conditional-GET logic (`conditional.rs`, `ui.rs`) for docs only. No frontend build or pnpm workspace in this repository.

---

## 3. Target Architecture

### 3.1 Vocabulary

| Term | Meaning |
| --- | --- |
| **Authorization server (AS)** | The Mattrax server's OAuth endpoints, hosted login UI, consent, device and enrollment screens. |
| **Resource server** | The HTTP API under `/api/v1`. Validates opaque bearer tokens. Same process as the AS. |
| **OAuth client** | Anything obtaining tokens: built-in web/CLI/desktop clients, CIMD clients and DCR clients. |
| **Account** | Administrator listed in `accounts:`. Holds OAuth tokens. |
| **User** | Person managed by a tenant. SAML only. Has a browser session during enrollment; never holds OAuth tokens in this pass. |
| **Browser session** | AS cookie session for a signed-in account or user. Separate from OAuth grants. |
| **CIMD** | Client ID Metadata Document (`draft-ietf-oauth-client-id-metadata-document`): a JSON document whose HTTPS URL is the `client_id`. |

### 3.2 Protocol surface

OAuth 2.1 profile: authorization code with mandatory PKCE S256, no implicit/ROPC, exact redirect URI matching (RFC 8252 loopback port rule for native clients), rotating refresh tokens, `iss` in authorization responses (RFC 9207).

| Endpoint | Purpose |
| --- | --- |
| `GET /.well-known/oauth-authorization-server` | RFC 8414 metadata, including `scopes_supported` (generated from the endpoint scope declarations), `client_id_metadata_document_supported: true` and `registration_endpoint`. |
| `GET /.well-known/oauth-protected-resource` | RFC 9728 metadata for `/api/v1`. 401s send `WWW-Authenticate: Bearer resource_metadata="..."`. |
| `GET /oauth/authorize` | Validates client, redirect URI, PKCE and scopes; stores an `oauth_requests` row; sends the browser to the SPA. Errors go only to a validated redirect URI. |
| `POST /oauth/token` | `authorization_code` + PKCE, `refresh_token` rotation, `urn:ietf:params:oauth:grant-type:device_code`. |
| `POST /oauth/revoke` | RFC 7009, ownership-checked, idempotent. |
| `POST /oauth/device_authorization` | RFC 8628 device grant for CLI/SSH/headless clients. |
| `POST /oauth/register` | RFC 7591 open registration of public clients. Rate-limited and capped. |

There is no introspection endpoint: the only resource server is the AS itself. Add RFC 7662 later if a separate resource server appears.

Every token is an account token for the server API. Tenant access is checked per request against `tenant_accounts`, so one login works across every tenant that lists the email.

#### Clients

- **Built-in official clients:** constants in the binary for web, CLI and desktop. Work on self-hosted servers without reaching `mattrax.app`. Native clients may use loopback redirects with ephemeral ports. Built-in clients skip the consent screen.
- **CIMD clients:**
  - `client_id` must be HTTPS with a path, no userinfo or fragment, compared as an exact string to the fetched URL.
  - Fetch with a short timeout, no redirects, a size cap and a JSON content type. Validate required fields and redirect URIs.
  - SSRF protection: resolve DNS and reject loopback/private/link-local/metadata addresses, and connect to the checked address. A server setting allows private/local URLs for self-hosted/dev.
  - **In-memory cache with a short TTL.** No ETag revalidation. The metadata used is snapshotted onto the `oauth_requests` row for consent and onto the session for tracing.
- **DCR clients:** `POST /oauth/register` creates a public client (PKCE required) in `oauth_clients`. Validate exact redirect URIs; allow only HTTPS, native custom schemes and loopback HTTP. Rate-limit by IP and cap the total registrations. Confidential clients are deferred.
- Third-party clients (CIMD and DCR) see the consent screen on every authorization; there is no remembered consent.

#### Authorization request parameters

Standard only: `response_type=code`, `client_id`, `redirect_uri`, `scope`, `state`, `code_challenge`, `code_challenge_method=S256`, optional `login_hint` and `prompt`. No Mattrax extensions and no `resource`/`authorization_details`: there is one resource and one principal type for tokens.

#### RBAC and scopes

- Full group:action permission names are the OAuth scopes: `account:read`, `tenants:read`, `tenants:write`, `deployments:read`, `deployments:write`, `deployments:approve`, `deployments:promote`, `secrets:read`, `secrets:write`, `files:read`, `files:write`, `devices:read`, `devices:manage`, `enrollments:create`, plus `offline_access` for refresh tokens.
- Roles are defined in code. The initial role is **administrator** (every account listed in a tenant's configuration). The role → permission map is extensible so finer roles can be added later, including from tenant configuration, without renaming scopes.
- **Every `/api/v1` endpoint declares its required scope on its definition in `crates/api`.** Declaring a scope, or explicitly marking the endpoint as public or admin-token, is mandatory, so an unmapped endpoint does not compile. The same declaration feeds the OpenAPI security requirements and `scopes_supported`. See 3.8 for the Ruse design.
- Effective access = role permissions ∩ granted token scopes ∩ tenant membership. Approve/promote require a Mattrax account token; GitHub Actions OIDC callers keep their existing restrictions.
- Consent screens show scopes in human terms.

#### Authorization-server UI API

A small cookie-authenticated JSON API for the SPA. It is not part of the public client API. CSRF-protected on every POST.

| Endpoint | Purpose |
| --- | --- |
| `GET /auth/session`, `DELETE /auth/session` | Current browser session; logout. |
| `POST /auth/email/start`, `POST /auth/email/verify` | Email code (accounts only). Reuses `logins`. |
| `POST /auth/passkey/options`, `POST /auth/passkey/verify` | WebAuthn options/verify with `mode=login|register` (accounts only; register requires a session). |
| `GET /auth/sso/{provider}/start`, SAML ACS, OIDC callback | Tenant IdP sign-in. |
| `GET /auth/requests/{id}`, `POST /auth/requests/{id}` | Pending OAuth request context (client, redirect host, scopes, signed-in identity) and approve/deny. A device-flow user code resolves to the same request id, so consent and device approval share these endpoints. |
| `GET /enroll/{session}/context`, `POST /enroll/{session}` | Enrollment context and decision (see 3.4). |

The old `/auth/login`, `/auth/login/{id}/verify`, `/auth/refresh`, `/auth/logout` and `/auth/tokens` endpoints are removed. `GET /api/v1/me` returns the current identity and token info.

### 3.3 Screens

Port the visual style of `main`'s login page:

- **`/login`:** email first. Accounts get passkey sign-in (including conditional UI) or an email code. If the email's tenants have SSO, offer it. Users only reach SAML.
- **Email code:** six-digit input, resend, attempts-left/expired errors, `autocomplete="one-time-code"`.
- **Passkey registration:** prompt after login for accounts. Passkey list/remove belongs in the dashboard later.
- **SSO redirect:** "Redirecting to …" with retry/change-email recovery.
- **Consent / device approval (one screen):** client name, logo, exact redirect origin, scopes, signed-in identity, a warning for CIMD/DCR clients; Approve/Deny. Device flow adds user-code entry in front of it.
- **Enrollment:** tenant name, device platform/mode, key fingerprint, signed-in identity; accounts choose tenant-owned or a specific user; users enroll for themselves.
- **Error:** invalid/expired requests, logout and session expiry. Never redirects to an unvalidated `redirect_uri`.

### 3.4 Enrollment

1. Keep the device enrollment start/completion protocol (CSR, PKCE-like device binding, `state`, certificate issuance) in `management.rs`.
2. Enrollment start returns `https://<server>/enroll/{session}` instead of the HTML page URL.
3. The enrollment screen requires a browser session. Accounts sign in with passkey, email code or SSO; users sign in with the tenant's SAML IdP. The tenant is known from the enrollment session.
4. On approval the server atomically records the approver (account email or user identity) and the optional assigned user on the enrollment session, then redirects to the device callback (`mattrax://enroll/callback` on Android, the Windows equivalent). The device finishes with its existing completion request.
5. User eligibility is a policy hook that allows all users for now.
6. Remove `android_pages.rs`, the HMAC approval tokens and the duplicated email-code flow. Update `crates/android-dm-engine` and the Android app; Windows uses the same screen.

### 3.5 SSO

- Tenant YAML block (e.g. `tenant.sso.providers`): id, display name, protocol (`saml` or `oidc`), IdP metadata/certificates/issuer or client id/secret (`!Secret`), allowed email domains, attribute/claim mapping.
- **Accounts:** any method that proves the email signs the account in; there is no per-account auth mode. SSO never grants admin by itself: the email must still be listed in `accounts:`. A per-tenant "require SSO" setting can come later.
- **Tenant scoping (security):** accounts span tenants by email, so an SSO login is only trusted for tenants that configure that IdP, and only for emails in the provider's allowed domains. A browser session created by tenant A's IdP does not reach tenant B's resources unless B trusts the same IdP; such a session can only produce tokens limited to the tenants that trust it.
- **Users:** SAML only. Identity is tenant + IdP issuer + NameID, plus email.
- **Discovery:** email → `tenant_accounts` → those tenants' configured providers. Enrollment already knows the tenant. No separate domain index tables; cache parsed provider config per active deployment.
- **Bootstrap:** config applies only after a deployment is promoted. Email code, passkeys and the admin token remain the fallback when SSO is misconfigured.
- **Self-hosted fallback:** server-env SSO provider for single-tenant servers without tenant config.
- **SAML 2.0:** SP metadata/ACS, signed assertion validation with XML signature-wrapping defenses, issuer/audience/recipient/time checks, certificate rotation, NameID/attribute mapping.
- **OIDC:** authorization code + PKCE/state/nonce, ID-token signature/issuer/audience/expiry validation with cached JWKS, `email_verified`.

### 3.6 Web UI and pnpm monorepo (Part A)

```
pnpm-workspace.yaml        # packages/*, apps/mattrax/web
package.json
packages/ui/               # all of packages/ui from main
apps/mattrax/web/          # Vite CSR app: auth screens only
  index.html
  vite.config.ts
  public/
    favicon.ico            # moved from apps/mattrax/assets/favicon.ico
    assets/brand/...
  src/
    main.tsx
    app.tsx
    app.css
    routes/...
```

- Move all of `packages/ui` with its dependencies (`@ui-sdk/core`, `@ui-sdk/solid`, `class-variance-authority`, `clsx`, `tailwind-merge`, Solid/Tailwind dev deps).
- Use the versions from `main`'s catalog: Solid 2, `@solidjs/web`, `@solidjs/router` 2, `@solidjs/vite-plugin`, Tailwind 4 + `@tailwindcss/vite`, `tw-animate-css`, Geist, Vite Plus (`vp`). CSR only.
- Port the important UI in Part A: app shell, brand, `/login` email entry, email code and error screens as static screens against stubbed data. Part B wires them to the new endpoints and adds consent, device, enrollment and passkey screens.
- Production build exports to `apps/mattrax/web/dist` (`index.html`, hashed `assets/*`, public files).
- Dev: the Vite dev server (with HMR WebSocket) is the browser origin and proxies API/OAuth/protocol routes to `mattrax serve`.
- `app.css` imports `tailwindcss` and `@mattrax/ui/styles.css` and registers `@source` for `packages/ui/src`.

### 3.7 Ruse static assets (Part A)

New `ruse-static` crate:

- **Asset source:** debug builds read `apps/mattrax/web/dist` from disk per request; release builds embed it at compile time and fail clearly if it is missing.
- **Serving:** GET/HEAD, MIME types, traversal protection, index files, SPA fallback to `index.html` only for non-API/non-protocol GET routes (API 404s are never swallowed).
- **ETag:** strong ETag from content hash; `If-None-Match` (weak, list, `*`) → `304`.
- **Cache policy:** HTML/SPA fallback `no-cache`; hashed `/assets/*` `public, max-age=31536000, immutable`; other public files ETag with moderate max-age.
- Move the conditional-GET helper out of `ruse-openapi` so docs and static assets share it.
- Tests: ETag/304, cache headers, SPA fallback, traversal.
- In `apps/mattrax`: remove the hardcoded favicon handler, serve `favicon.ico` from `public/`, redirect `/` to the login UI (docs stay at `/api/docs`).

### 3.8 OAuth crate and Ruse security requirements (Part B)

- **Protocol crate:** evaluate `oauth-as` (MIT/Apache), `grantry` (MPL-2.0; check AGPL compatibility) and `oauth-provider` (Apache-2.0) for API fit, maintenance, licence and whether their storage model fits `mttx-depot`. Use protocol types/validation only, not their HTTP adapters.
- **Mattrax-specific code** lives in `mttx-api-backend` or a new `mttx-oauth` crate: storage over `mttx-depot`, email code/passkeys/SSO, browser sessions, consent, CIMD/DCR policy, enrollment integration, RBAC.
- **Ruse per-endpoint security** (modelled on Effect HttpApi middleware; Ruse 0.2.1 already has typed middleware with provides/requires and per-API/group/endpoint security, so most of this lives in Mattrax):
  - Each `/api/v1` endpoint in `crates/api` lists exactly one access middleware in its type: `TenantScope<S>` (tenant routes; needs `:tenant` in the path), `AccountScope<S>` (account routes such as `/api/v1/me`), `AdminOrScope<S>` (`createTenant`) or `Public` (OAuth protocol, `.well-known`, health, signed blob URLs). `S` is a scope type such as `DeploymentsApprove`.
  - The guard layer validates the OAuth access token or GitHub Actions OIDC token, checks tenant membership (404 for non-members, so tenant ids don't leak), and requires `S` in both the token's scopes and the role's permissions. It provides a `TenantCaller<S>`/`AccountCaller<S>`; a handler that asks for a different scope does not compile. GitHub OIDC callers never hold `deployments:approve`/`deployments:promote`, which replaces the separate `is_account()` check.
  - Caller constructors are hidden and banned by clippy outside `api-backend/src/auth.rs`, because the types live in `crates/api` but are built in `api-backend`.
  - Mattrax owns the scope list (`ALL_SCOPES`), access middleware, caller types, guards and the role → permission map. A test checks the scopes collected from the router match `ALL_SCOPES`, which also feeds `scopes_supported`. As a backstop, the server refuses to start if any `/api/v1` endpoint lacks a scope and isn't `Public`, or a `TenantScope` endpoint has no `:tenant`.
  - **Ruse changes (one PR, ~150 lines plus tests):**
    1. `Middleware::SCOPES` constant (default empty), exposed as `ErasedEndpoint::scopes()` and written into OpenAPI security scope arrays. Non-breaking.
    2. `SchemeKind::OAuth2 { flows }` and `OpenIdConnect`, plus an `OAuth2<N>` scheme that extracts the token like `Bearer`. Additive. OAuth URLs in OpenAPI are relative or rewritten with `OpenAPI::Transform`, since the public URL isn't known at compile time.
    3. `ApiDef::Policy` with an `Admits<Own>` bound checked in `handle`/`handle_with`, so Mattrax's `V1` API rejects any endpoint without exactly one access declaration at `cargo build`. Breaks existing `ApiDef` impls (Mattrax only uses `()`).
  - Without change 3, a wrapper `handle` plus a clippy `disallowed-methods` ban on `Endpoint::handle` works, but a missing scope then fails only `cargo clippy`, not `cargo build`. Prefer the Ruse change.
- Protocol endpoints use OAuth wire formats (form-encoded requests, standard metadata JSON). A generic `ruse-oauth` crate is not planned.

### 3.9 Data model

Changes to existing tables plus three new ones. SQLite and MySQL migrations, with depot conformance tests.

| Table | Change |
| --- | --- |
| `logins` | Unchanged; email codes. |
| `sessions` | Add `kind` (`browser` or `oauth`), `principal` (`account` or `user`; `user` only for browser sessions), `client_id` + client snapshot/source (`built-in`, `cimd`, `dcr`), `scopes`, `idp` (issuing IdP for SSO sessions, for tenant scoping), and a WebAuthn challenge column for in-progress passkey ceremonies. A browser session is a `sessions` row with `kind = browser`. |
| `refresh_tokens` | Unchanged; rotation and reuse detection. Reuse revokes the session. |
| `api_tokens` | Access tokens only: drop `kind` and `name`; `session_id` becomes required. Client and scopes come from the session. |
| `passkeys` (new) | Keyed by account email: credential id, public key, counter, transports, AAGUID, name, created/last used. |
| `oauth_requests` (new) | One state machine for authorization-code and device flows: id, client id + snapshot, redirect URI, scopes, PKCE challenge, `state`, approving browser session, status (`pending`, `approved`, `denied`, `code_issued`, `consumed`), `code_hash` (≈60s TTL, single use), `device_code_hash`, `user_code`, poll interval, expiry. |
| `oauth_clients` (new) | DCR clients: generated id, metadata, redirect URIs, created/updated, registering IP. |
| Enrollment sessions / devices | Add `approved_by` (account email or user identity) and `assigned_user_issuer`, `assigned_user_subject`, `assigned_user_email`. Drop the browser-code columns. |

Not needed: an accounts table (accounts come from configuration), a WebAuthn challenge table, a consent table, role/permission tables (roles are in code), a user identity table (the identity lives on the enrollment/device), IdP domain index tables, and a CIMD cache table. Tracing uses the client recorded on `sessions`; a general audit log is in section 5.

### 3.10 Security requirements

- PKCE S256 mandatory; reject `plain`; exact redirect URIs (loopback port rule only); single-use codes; `state` echoed; `iss` in responses.
- Hash every token, code and secret at rest. Access tokens ~15 minutes; refresh rotation with absolute session expiry; reuse revokes the session.
- Browser session cookie: `HttpOnly`, `Secure`, `SameSite=Lax`; CSRF token on every AS POST; `Cache-Control: no-store` on token responses and sensitive pages; no tokens in URLs, logs or referrers.
- WebAuthn: strict RP ID/origin, single-use challenges, counter handling; registration requires a signed-in account.
- CIMD: SSRF protections above. DCR: redirect URI validation, rate limits and caps. Never render `logo_uri` or client links as trusted HTML.
- RBAC on every route, fail closed at compile time; scopes ∩ role permissions ∩ tenant membership; approve/promote need an account token.
- SSO sessions scoped to the tenants that trust the issuing IdP; SAML signature-wrapping defenses; OIDC state/nonce/PKCE; users never get local credentials or tokens.
- Rate limits on email sends, code verification, WebAuthn, token, device, registration and CIMD fetches; no account enumeration.
- Auth SPA headers: CSP, `frame-ancestors 'none'` (check Android/Windows webview needs), referrer policy, nosniff.
- Consent distinguishes built-in, CIMD and DCR clients and shows the exact redirect origin.
- Device flow: high-entropy, short-lived user codes; rate-limited entry.

---

## 4. Implementation Phases

### Part A: Ruse static assets and UI foundations

1. **`ruse-static`:** asset source (disk in debug, embedded in release), MIME/traversal/SPA fallback, ETag/304, cache tiers, shared conditional-GET helper with `ruse-openapi`, tests.
2. **Workspace and UI:** pnpm workspace, move all of `packages/ui`, scaffold `apps/mattrax/web`, port the login/email-code/error screens as static UI, production build to `dist/`, Vite dev server with HMR and proxy to `mattrax serve`.
3. **Wire into `mattrax serve`:** serve `dist/`, move the favicon, `/` → login, verify debug/release and caching behaviour.

### Part B: Auth

4. **Ruse security requirements + RBAC:** land the Ruse PR (`Middleware::SCOPES`, `OAuth2` scheme kind, `ApiDef::Policy`) in `~/gh/specta-rs/ruse` and release it; in Mattrax add `ALL_SCOPES`, the access middleware and caller types, annotate every `crates/api` endpoint, add the guards, the code-defined administrator role, the scope-list test and the startup check.
5. **OAuth core:** choose the protocol crate, migrations (section 3.9), metadata endpoints, built-in/CIMD/DCR clients, authorize/token/revoke/device endpoints, token validation in `auth.rs`. Tests: PKCE, redirects, CIMD SSRF, DCR limits, device flow, rotation/replay, revocation.
6. **Sign-in and consent:** browser sessions, email code, passkeys, the AS UI API, consent/device screens wired end to end.
7. **CLI and cutover:** `mttx auth login/status/logout` on loopback PKCE + device flow; admin-mode `createTenant` returns an OAuth grant (access + refresh token for the built-in CLI client) for the owner instead of a personal token; `mttx init` uses it; remove `/auth/*` and personal tokens; update docs/OpenAPI.
8. **Enrollment:** `/enroll/{session}` screen and decision, device callback, Android engine/app updates, Windows reuse, remove `android_pages.rs`.
9. **SSO:** SAML and OIDC config, server-env fallback, discovery via `tenant_accounts`, IdP tenant scoping, SAML user identity for enrollment, tests with mock IdPs.
10. **Hardening:** lifetimes, rate limits, headers, docs, remove mailer duplication.

---

## 5. Deferred

- **User enrollment eligibility** (domain/group/claim rules); policy hook allows all for now.
- **Tokens for users** and user-facing API flows.
- **Finer RBAC roles**, including roles from tenant configuration, without renaming scopes.
- **Confidential OAuth clients.**
- **Remembered consent** for third-party clients.
- **Token introspection (RFC 7662)** for a separate resource server.
- **General audit log and admin UI** for clients, sessions and revocation. Sessions already record the client.
- **Passkey management UI** in the dashboard.
- **SSO provider presets/configuration UI.**