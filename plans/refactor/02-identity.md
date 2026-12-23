# 02. Identity, sign-in and sessions

Depends on: 01. Runs in parallel with 03 through the `Caller` contract (`03-rbac.md`).

## Providers

A **provider** is a SAML or OIDC identity provider that people sign in through. Providers are defined in two places, with the same schema.

### Server provider (env)

There is exactly one server provider. Like every server setting, it comes only from environment variables (part 01 §1a). It has the same meaning as a tenant provider, flattened into strings. It is used at `/login`, and it is the only way to create tenants.

| Env | Meaning |
|---|---|
| `MATTRAX_SSO_NAME` | Display name. |
| `MATTRAX_SSO_SAML_METADATA_URL` or `MATTRAX_SSO_SAML_METADATA` (the XML, or `@/path`) | A SAML provider, by metadata. |
| `MATTRAX_SSO_OIDC_ISSUER`, `MATTRAX_SSO_OIDC_CLIENT_ID`, `MATTRAX_SSO_OIDC_CLIENT_SECRET` (optional), `MATTRAX_SSO_OIDC_AUTHORIZATION_PARAMS` (query-string form) | An OIDC provider. |
| `MATTRAX_SSO_MAX_SESSION_AGE` | Default `12h`. See "How long a session lasts". |
| `MATTRAX_LOGIN_CLAIM` | Who may use `/login` and create tenants. One rule: `name=value` (equal to a string claim, or contained in an array claim), `email=…` or `email_domain=…`. |

**Defaults**

- **Cloud Services on** (`MATTRAX_SERVICES_URL` isn't `off`) **and no `MATTRAX_SSO_*` set:** the server provider is Mattrax SSO. Its issuer is the Services URL, its `client_id` is `MATTRAX_PUBLIC_URL`, and it is a public client using PKCE.
- **`MATTRAX_SERVICES_URL=off`:** a `MATTRAX_SSO_*` provider is required, and the server won't start without one.
- **`MATTRAX_LOGIN_CLAIM`:** required unless the server is in cloud mode (part 06). In cloud mode any Mattrax account may use `/login`, and Cloud Services gates tenant creation.
  - With Mattrax SSO, the first value must be `email=` or `email_domain=`. The organisation claim only lists organisations that already have an active link to this server, so it matches nobody before the first link exists. Operators can switch to it after linking (`docs/self-hosting.md`).
- **Cloud mode** always uses Mattrax SSO, and refuses `MATTRAX_SSO_*`.

Access entries refer to the server provider as `provider: server`.

### Tenant providers (`tenant.providers`)

```yaml
tenant:
  providers:
    - id: entra
      name: Acme (Entra ID)
      saml:
        metadata_url: https://login.microsoftonline.com/<entra-tenant>/federationmetadata/2007-06/federationmetadata.xml?appid=<app>
    - id: google
      name: Acme (Google Workspace)
      saml:
        metadata: |
          <EntityDescriptor …>…</EntityDescriptor>
    - id: okta
      name: Acme (Okta)
      oidc:
        issuer: https://acme.okta.com
        client_id: 0oa…
        client_secret: !Secret okta-client-secret@1
        authorization_params: { }
      max_session_age: 12h
    - id: github                      # token provider: no client_id
      oidc:
        issuer: https://token.actions.githubusercontent.com
        audience: https://mdm.acme.com   # optional; defaults to MATTRAX_PUBLIC_URL
```

There is one list of providers, and every provider is either:

- **a sign-in provider**: `saml`, or `oidc` with a `client_id`. People sign in through it at `/login/:tenant`, and it produces sessions.
- **a token provider**: `oidc` without a `client_id`. It accepts bearer tokens whose `aud` is its `audience`, such as from GitHub Actions or AWS, and can't be used to sign in (part 03).

`tenant.sso` is removed; providers move up to `tenant.providers`.

**Removed fields** (`crates/config-schema/src/lib.rs:376-452`):

- `protocol` (the `saml` or `oidc` key implies it);
- `allowed_domains`;
- SAML `issuer`, `sso_url`, `certificate`, `email_attribute` and `name_attribute`;
- OIDC `email_claim`, `name_claim` and `scopes`.

**Fixed claim handling.** A provider can't change how claims are read, which is what makes cross-tenant acceptance safe:

- **OIDC**
  - The server always requests `openid email profile offline_access`. `authorization_params` can add parameters (such as Google's `access_type=offline&prompt=consent`) but can't change `scope`, `redirect_uri`, `response_type`, `state`, `nonce` or PKCE.
  - The subject is `sub`.
  - `email` is used only when `email_verified` is true.
  - All other claims are taken as they come.
- **SAML**
  - The subject is the NameID. Assertions with a `transient` NameID format are refused, because their subject changes on every sign-in.
  - `email` comes from the `email` attribute, then the standard `http://schemas.xmlsoap.org/ws/2005/05/identity/claims/emailaddress` attribute, then the NameID when its format is `emailAddress`. The order is fixed, with no mapping per provider.
  - Attributes become multi-valued claims, keyed by their full names. For example, Entra's groups arrive as `http://schemas.microsoft.com/ws/2008/06/identity/claims/groups`.

**Validation:** provider IDs and identity keys are unique within a tenant, and a tenant provider whose identity equals the server provider's is refused. Access entries name a provider by `id`, and are compiled to its identity key. Use `provider: server` instead.

### SAML is configured by metadata only

Both forms must contain exactly one `EntityDescriptor` with an `IDPSSODescriptor`. Aggregates are refused. Every assertion's `Issuer` must equal that entity ID.

| | `metadata_url` (Entra, Okta, most IdPs) | inline `metadata` (Google Workspace) |
|---|---|---|
| Certificate rotation | Automatic. The metadata is refetched after 10 minutes, and at most once a minute on an unknown certificate. | Edit the configuration and deploy. Google's certificates last 5 years. |
| Identity | The URL (`https`). | The entity ID plus the SHA-256 of the sorted set of all signing certificates. |
| Trade-off | Depends on the IdP serving metadata. | Rotation changes the identity, so sessions through the old certificates end and people sign in again. |

One metadata value replaces the entity ID, SSO URL and certificate fields, and avoids the mismatches that copying three values by hand causes.

### Fetching provider documents (SSRF)

Every outbound request driven by tenant configuration goes through one `SafeResolver` HTTP client (`oauth.rs:88-123`, kept and moved to `oidc.rs`). That covers SAML `metadata_url`; OIDC discovery, `jwks_uri`, the token endpoint (code exchange and refresh) and UserInfo for tenant providers; and token providers (part 03). Endpoints named in a discovery document are as untrusted as the document. Today's `sso.rs:544-550` `http_client()` has no such guard, and it is deleted. The client enforces:

- `https` only;
- no redirects;
- no private, loopback or link-local addresses. Today's `SafeResolver` only sees hostnames, because reqwest skips the resolver for IP-literal hosts (`oauth.rs:86-121`). So the client wrapper also checks each URL before sending: an IPv4 or IPv6 literal host (IPv4-mapped IPv6 normalised first) must pass `is_public_ip`.

A discovery document's `issuer` must equal the configured issuer. The env server provider may use private addresses.

### Natural identity

Every provider has an **identity key**. It is stored on sessions and in the access index (part 03):

- OIDC sign-in provider: `oidc:{issuer}#{client_id}`, the ID token's audience.
- OIDC token provider: `oidc-token:{issuer}#{audience}`. The different prefix keeps the two kinds apart: a session can never match a token provider, and a bearer token can never match a sign-in provider, even with the same issuer and audience.
- SAML: `saml:{metadata_url}`, or `saml:{entity_id}#{sha256(sorted signing certs)}`

A session **came through the server provider** when its key equals the current server provider's key.

**A tenant accepts a session when both of these hold:**

1. The session's key equals the identity of one of the tenant's providers. Or the session came through the server provider, and the tenant's access uses `provider: server`.
2. `now − claims_checked_at` is within that provider's `max_session_age`. For the server provider this is `MATTRAX_SSO_MAX_SESSION_AGE`.

Every tenant enforces its own lifetime, so a tenant can't extend another tenant's sessions.

Routes with no tenant (`Session`, `TenantCreator`, starting an approval, `GET /auth/session`) apply the same check against the session's `origin` provider. A session counts as signed in only while its origin provider would still accept it. Their `401 session-expired` carries the provider and, for `server@<tenant_id>` and `<tenant_id>/<provider_id>` origins, the tenant, so re-signing in goes back through the same start URL and isn't refused by the login claim.

### Fixed SP endpoints: one IdP app per directory per server

| Route | Purpose |
|---|---|
| `GET /auth/sso/metadata` | SAML SP metadata. The SP entity ID is this URL. |
| `POST /auth/sso/acs` | SAML ACS. |
| `GET /auth/sso/callback` | OIDC redirect. Mattrax SSO's only allowed redirect URI is `{origin}/auth/sso/callback`. |

A company registers one Entra or Google app per Mattrax server, and every one of its tenants on that server declares it. Entra's "unique identifier per enterprise app" rule holds, because the identifier is per server.

## Sign-in

| Entry | Offers | Used by |
|---|---|---|
| `/login` | The server provider. `MATTRAX_LOGIN_CLAIM` is enforced at the callback. Anyone who doesn't match is told to use their organisation's start URL. | Tenant creators and administrators. Cloud users (Mattrax accounts). |
| `/login/:tenant` (start URL) | The tenant's providers, plus the server provider when access uses `server`. No login claim. | Everyone else. Also the "Sign on URL" for the Entra or Google app tile. |
| `/approvals/:id` | With a tenant, the same options as `/login/:tenant`. With no tenant, the server provider only, with the login claim applied. | `mttx` and Android enrollment. |

**Supporting routes**

- **`GET /auth/providers?tenant=`** returns the sign-in options (ID, name and protocol) for the server or for a tenant. It replaces `GET /auth/sso/providers?email=`.
  - Deleted along with it: the email-domain lookup, `tenant_sso_domains`, `sync_sso_domains`, `tenant_list_by_sso_domain`, `parse_domains` and `domain_matches`.
- **`POST /auth/sso/start {provider: server|<tenant>/<id>, tenant?, return_to, approval?}`** builds a signed `state` (a random state ID, provider reference, tenant, return path, approval ID, nonce) and redirects to the IdP. The PKCE verifier is never in `state`, which travels through the IdP and the callback URL: it is derived as `HMAC(MATTRAX_SECRET_KEY, "pkce" ‖ state_id)`, so it stays stateless and never leaves the server.
  - It's a POST from the sign-in, enrollment and approval pages, and requires `Origin` to equal `MATTRAX_PUBLIC_URL` whether or not a cookie is present. A cross-site link can't start a sign-in that replaces the victim's session with the attacker's identity.
  - `return_to` must be a path on the same origin.
  - The state is bound to the browser with a cookie, as today (9b56d5e5). The cookie is `SameSite=None`, because a SAML ACS is a cross-site POST.
- **What the callback checks:**
  - **No tenant and no approval** (`/login`): the login claim.
  - **A tenant**, from `tenant` or from the approval: that tenant must accept the new identity. No login claim, so people granted through `provider: server` without matching the claim can still sign in to that tenant.
  - **A tenantless approval:** the login claim.
  - `TenantCreator` and `can_create_tenants` check the login claim again on every request, so tenant creation stays gated.

**Rules**

- **SP-initiated only.** Unsolicited SAML responses are refused. App-portal tiles point at the start URL.
- **SAML replay markers:** `ephemeral_values` kind `saml-assertion`, key `{identity_key}:{assertion_id}`, expiring at `NotOnOrAfter` + 60s.

## Protocol libraries

The protocols come from crates. Mattrax code is limited to configuration, caching, the SSRF-safe HTTP client, and turning results into sessions and claims. All three crates are pure Rust, with no C dependencies.

| Use | Crate | Mattrax code that remains |
|---|---|---|
| SAML SP | `saml` 0.1.0-alpha.6, already a dependency (fork pinned at `Cargo.toml:79`; upstream the base64/quick-xml bump and drop the fork). It verifies signatures with XSW, XXE and DTD protections and an algorithm policy, and checks Destination, audience, recipient, `NotOnOrAfter`, `InResponseTo` and the issuer against metadata. | The single-`EntityDescriptor` check before `IdpDescriptor::from_metadata_xml` (which otherwise takes the first IdP of an aggregate); refusing expired metadata (`validUntil`); the transient-NameID refusal; attributes to claims; the identity key (`verifying_cert_fingerprint`); and `consume_response_async` with a replay cache on `ephemeral_values`. Set `allow_unsolicited: false` (`sso.rs:610`), and emit SP metadata with `sp.metadata_xml` (feature `metadata-emit`). |
| OIDC sign-in | `openidconnect` 4.1, `default-features = false`, with our HTTP client passed as an async closure. It does discovery (with the issuer check), authorization URLs with state, nonce, PKCE and extra parameters, code exchange, refresh, UserInfo (with the `sub` check), and `IdTokenVerifier` (RS256, ES256, ES384). | The nonce lives in the signed `state`, and the PKCE verifier is derived from the state ID ("Supporting routes"), so it stays stateless across replicas. Refreshed ID tokens use a verifier that skips the nonce, and `iss` and `sub` are compared with the session. Client authentication follows discovery's `token_endpoint_auth_methods_supported`: `client_secret_basic`, else `client_secret_post`, else `none` for public clients. There's no config field for it. Claims for access matching are the verified payload as JSON, so nested and custom claims work. |
| Bearer tokens (token providers) | `jsonwebtoken` 12, already a dependency (`rust_crypto`): `DecodingKey::from_jwk` and `Validation` with RS256, ES256 and ES384. | Checks `iss`, `aud`, `exp` and `nbf`; no nonce, `iat` or `azp` rules. Claims as JSON. |

**One per-issuer cache** (`oidc.rs`) feeds both JWT paths. It is keyed by `(issuer, fetch policy)`: the env server provider's entry uses the permissive client, and every tenant-driven entry uses the `SafeResolver` client, so a tenant naming the server's issuer can't reuse or trigger a permissive fetch. Each entry stores the discovery document and the raw JWKS JSON for 10 minutes, parsed into each crate's types on use. An unknown `kid` (read from the token header first) triggers a refetch, at most once a minute per entry. Failures aren't cached.

**Deleted:**

- from `sso.rs`: `discovery()` and `http_client()`; the hand-written PKCE, nonce and authorization URL in `start_inner`; the token exchange and JWKS decode in `callback_inner` (`:1019-1102`), including the first-key fallback (`:1066`); the synthetic `EntityDescriptor` built from `issuer`/`sso_url`/`certificate` (`:571-589`) and `xml_escape`; the in-memory replay check (`:923-933`);
- from `oidc.rs`: the GitHub-only `OidcVerifier` with its hard-coded JWKS URL and RS256-only `Claims` (`:74-200`).

## Sessions

```sql
CREATE TABLE sessions (
  id                TEXT PRIMARY KEY,
  secret_sha256     BLOB NOT NULL UNIQUE,
  jkt               TEXT NULL,          -- DPoP thumbprint; null = browser cookie
  provider          TEXT NOT NULL,      -- identity key
  origin            TEXT NOT NULL,      -- 'server', 'server@<tenant_id>' (signed in through that tenant's start URL) or '<tenant_id>/<provider_id>'
  subject           TEXT NOT NULL,
  email             TEXT NULL,
  claims            TEXT NOT NULL,      -- JSON snapshot
  claims_checked_at TEXT NOT NULL,
  idp_refresh_token BLOB NULL,          -- encrypted; OIDC only
  created_at        TEXT NOT NULL,
  revoked_at        TEXT NULL
);
CREATE INDEX sessions_claims_checked ON sessions (claims_checked_at);
```

- **Merged in and dropped:** `api_tokens` and `refresh_tokens`. A session has exactly one secret: a cookie, or a DPoP-bound token. Every request looks it up, so revocation takes effect immediately.
- **Removed columns:** `kind`, `principal`, `scopes`, `idp`, `client_id`, `expires_at` and `last_used_at`. Lifetime comes from `claims_checked_at` (see "How long a session lasts").
- **Removed with them:**
  - the once-a-minute `last_used_at` write in `token_authenticate`;
  - the built-in OAuth clients `mttx-web`, `mttx-cli` and `mttx-desktop`.
- **Every sign-in is its own session**, with its own IdP grant. Refresh tokens are never shared.
- **The browser and `mttx` each hold one session per server.** Signing in through another identity replaces it.

### How long a session lasts

**OIDC with a refresh token.** When a request arrives and the claims are more than 5 minutes old:

1. The request claims the refresh with `ephemeral_insert` kind `session-refresh`, keyed by the session ID, expiring after 30 seconds. A request that loses the race re-reads the session: if the winner has written fresh claims it uses them, otherwise it answers `503 session-refreshing` with `Retry-After: 1`. It never runs on claims older than the refresh interval.
2. The winner recomputes the `origin` provider's identity key. If it no longer equals `sessions.provider` (the provider was removed or now points somewhere else), the session ends and nothing is sent to the IdP. Otherwise it refreshes through that configuration.
3. A refreshed ID token's `iss` and `sub` must equal the session's, or the session is revoked. If the refresh response has no ID token, the server reads UserInfo instead. Its `sub` must equal the session subject, or the session is revoked. Its `email` counts only when `email_verified` is true.
4. The server stores the rotated refresh token and the new claims. Only this step writes `claims_checked_at`, so a long IdP outage expires sessions instead of extending them.

When the refresh doesn't succeed:

- **Network error:** retry once with the same token. This needs Mattrax SSO's reuse interval (part 07).
- **Refused by the IdP:** the session is revoked.
- **IdP unreachable after the retry:** `503`.
- **Origin tenant removes or changes the provider, or is deleted:** the session ends (step 2).

Mattrax SSO's refreshed tokens carry the current organisation claim, so removing someone from an organisation takes effect within 5 minutes.

**SAML, and OIDC providers that issue no refresh token.** `claims_checked_at` is the sign-in time.

- A tenant whose `max_session_age` has passed answers `401 session-expired`, with the tenant and that tenant's matching provider reference.
- The web UI posts the browser back through `/auth/sso/start` for that provider and tenant. While the IdP session is alive, this happens silently.
- `mttx` restarts the device flow by itself.
- SCIM deprovisioning is follow-up #1118.

Access rules are evaluated against the stored claims on every request (part 03), so configuration changes take effect immediately, whatever the protocol.

**Purge** (part 01) deletes sessions that are revoked, or whose `claims_checked_at` is more than 90 days old.

**Sign-out:** `DELETE /auth/session` revokes the caller's session, whether it came from a cookie or a DPoP token. It doesn't sign the person out of the IdP.

## Credentials on the API

| Caller | Presents |
|---|---|
| Web UI | The cookie `__Host-mattrax_session` (HttpOnly, Secure, SameSite=Lax). For requests authenticated by this cookie with an unsafe method, `Origin` must equal `MATTRAX_PUBLIC_URL`. This covers `/api/v1` and `/auth`. |
| `mttx` | `Authorization: DPoP <secret>` plus a `DPoP` proof. |
| CI | `Authorization: Bearer <OIDC JWT>` from a token provider (part 03). |

`POST /auth/sso/start` and `POST /auth/approvals/:id` also require that `Origin`, with or without a cookie. The SAML ACS, `/oauth/token` and `/mdm/*` aren't authenticated by the cookie, so the `Origin` check doesn't apply to them.

**DPoP (RFC 9449)**

- ES256 only (post-quantum: #1109).
- `htm` is the request method.
- `htu` is `MATTRAX_PUBLIC_URL` plus the original path, which includes `/api/v1` for the API and is `/oauth/token` at the root. Scheme, host, port and path are normalised.
- `ath` is required when the proof accompanies a token.
- `iat` must be within 60 seconds.
- Stateless: no nonces and no `jti` cache.
- A key-bound token is only accepted with a matching proof.

## Approvals: one flow for the CLI and Android

A pending approval is a row in `ephemeral_values`, kind `approval`, keyed by a random ID and expiring after 10 minutes (15 for Android). Its value:

```
{kind: cli|android, tenant, state: pending|signed-in|approved,
 user_code,                      -- shown by the terminal or the device; typed by the approver
 cli: {secret_sha256} | android: {device_public_key, device: {model, os}},
 identity: {provider, origin, subject, email, claims, idp_refresh_token},
 binding_sha256, device_user: self|shared}
```

The same three steps apply to both kinds:

1. **Show.** `/approvals/:id` loads `GET /auth/approvals/:id`. It returns the kind, the device's reported model and OS (Android), the tenant name and the sign-in options. Never the code, which the approver must type. After sign-in, and only to a browser holding the approval-binding cookie, it also returns the signed-in identity and the person's choices. The page states plainly what is being approved: "This signs a terminal in to `<server>` as you" or "Enroll a device (<model>, <os>) in `<tenant>`".
2. **Sign in.** `POST /auth/sso/start` with `approval=<id>`. The callback creates **no session**. Instead it:
   - writes the signed-in identity into the approval (`ephemeral_update`, state `signed-in`);
   - sets a random approval-binding cookie, storing its hash;
   - returns to `/approvals/:id`.
   
   A browser that is already signed in still goes through the IdP, which is silent while the IdP session is alive. So the new session has its own grant.
3. **Approve.** `POST /auth/approvals/:id {approve|deny, user_code, device_user}`.
   - **The approver types `user_code`**, shown by the terminal or device. This stops approving a link that arrived on its own, but not phishing where the attacker sends the code too. The page is the defence against that: it says plainly what is being approved, how long ago the request started, and "Only continue if you started this yourself on the terminal or device in front of you." A wrong code counts as a deny and deletes the approval.
   - The binding cookie and a same-origin `Origin` are required.
   - People with `devices:manage` in the tenant may choose `shared` for Android.
   - On approve, the state becomes `approved`.

No link or GET request can approve anything on its own: approving always takes an explicit POST from the browser that signed in.

**CLI** (`kind: cli`)

1. `mttx` calls `POST /oauth/device_authorization {tenant?}`. The response contains:
   - `device_code = {approval_id}.{secret}`;
   - `user_code`, which `mttx` shows;
   - `verification_uri_complete = {public}/approvals/{approval_id}`;
   - `expires_in`.
2. `mttx` opens the browser if it can, and otherwise prints the URL. It always shows the code.
3. The approval page runs the sign-in and approve steps above. The approver types the code from the terminal (step 3 of the shared flow).
4. `mttx` polls `POST /oauth/token` (grant `urn:ietf:params:oauth:grant-type:device_code`) with a DPoP proof.
   - `cli.secret_sha256` (the hash of the `device_code` secret) only authenticates the poll.
   - When the row is approved, the server takes it, mints a new random `access_token`, and inserts the session from the stored identity, with the proof's `jkt` and the new token's hash as `secret_sha256`.
   - It returns `{access_token, token_type: "DPoP"}`. There is no expiry and no refresh token: the token lasts as long as the session.
   - There is no `slow_down` tracking. Volumetric limits belong to the proxy.
5. Without a tenant (`mttx init`, `mttx tenants list`), the approval offers the server provider, and `MATTRAX_LOGIN_CLAIM` applies.

**Android** (`kind: android`): see part 05.

**Abandoned approvals** expire through `ephemeral_purge`, and leave no session rows behind.

**Removed:**

- the user-code entry page (`/device`);
- `/auth/requests/:id` lookup by code, and its rate limit;
- the separate approval logic for enrollment (`enrollment.rs:289-399`).

## Routes

| Route | Status |
|---|---|
| `GET /auth/providers` | Replaces `GET /auth/sso/providers`. |
| `POST /auth/sso/start` | Replaces `GET /auth/sso/:provider/start`. |
| `GET /auth/sso/callback`, `POST /auth/sso/acs` | Replace the per-provider routes. |
| `GET /auth/sso/metadata` | New. |
| `GET /auth/session` | Kept. Returns the identity (provider name, subject, email), `claims_checked_at`, `via_server`, `server_provider: mattrax-sso \| saml \| oidc`, and `can_create_tenants`, which means the session came through the server provider and matches the login claim. Replaces `GET /me`. |
| `DELETE /auth/session` | Kept. Signs out any caller. `/oauth/revoke` goes. |
| `GET` / `POST /auth/approvals/:id` | Replace `/auth/requests/:id` and `/enroll/:session[/context]`. |
| `POST /oauth/device_authorization`, `POST /oauth/token` | Kept. Device-code grant only. |

**Removed:** `/me`, `/auth/email/*`, `/auth/passkey/*`, `/oauth/authorize`, `/oauth/revoke`, `/oauth/register`, `/.well-known/oauth-authorization-server` and `/.well-known/oauth-protected-resource`.

## Code removed in this part

- **Email codes and passkeys**
  - `login.rs`, and the passkey and email handlers in `auth_ui.rs`.
  - `PasskeyRecord` and `NewPasskey` (`crates/domain/src/oauth.rs`), the WebAuthn dependency, and the `logins` and `passkeys` tables.
  - The `OAuthService` `passkey_challenges` and `sso_replays`.
- **Third-party OAuth**
  - The authorization-code grant, client PKCE, consent, DCR, CIMD, the refresh grant, and `OAuthService::cache`.
  - `MATTRAX_ALLOW_PRIVATE_CIMD`, and the `oauth_clients` and `oauth_requests` tables.
- **Global identity:** `AccountIdentity`, `global_identity_required`, `is_tenant_provider`, `idp_allowed_for_tenant` and `require_global_identity`.
- **Server-wide providers:** `MATTRAX_OIDC_*` and `MATTRAX_SAML_*`, and the `env~` keys. They are replaced by `MATTRAX_SSO_*`.
- **Enrollment-specific sign-in:** `SsoStartQuery.enrollment` and `login_hint`, and the `/enroll/` special case in `finish_login`.
- **OpenAPI:** `OAuthScheme` (authorization code, refresh, scopes) becomes a DPoP scheme and a cookie scheme (`access.rs:105-113`).

## Tests

- **Delete:** `login_register.rs`, `auth_ui.rs`, `oauth_security.rs`, and most of `oauth.rs`.
- **Rewrite:** `sso.rs`, `oidc_sso.rs` and `sso_saml.rs`, on the testkit fakes.
- **New cases:**
  - acceptance across tenants by identity;
  - each tenant enforcing its own `max_session_age`;
  - multi-certificate inline metadata producing a different identity;
  - an aggregate metadata document being refused;
  - a transient NameID being refused;
  - Entra's email attribute being read;
  - a stale server session being refused by `TenantCreator`;
  - a refresh refused when the origin provider's identity changed;
  - a cross-site start refused by the `Origin` check;
  - a server-provider sign-in through a start URL without the login claim;
  - SSRF refused for a tenant `metadata_url`;
  - an OIDC refresh failure revoking the session;
  - SAML metadata past `validUntil` refused;
  - an IdP that only supports `client_secret_post`;
  - an approval requiring the POST, the binding cookie and the typed code;
  - a private-address `token_endpoint` or `userinfo_endpoint` refused, by hostname and by IP literal;
  - the device flow with DPoP;
  - the login claim.