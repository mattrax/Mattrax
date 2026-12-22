# Authentication Plan: The Server as an OIDC Relying Party

Status: planning
Date: 2026-12-22

## Summary

Mattrax servers stop storing credentials and stop knowing about any particular identity provider. A tenant's configuration lists the identity providers it trusts: SAML or OIDC for people, and OIDC trust rules for workloads such as CI. Mattrax accounts live only on mattrax.app (`apps/landing`). mattrax.app offers **Mattrax SSO**, a standard OIDC provider, and to the Rust server it is just another provider that a tenant may list. There are no passkeys, email sign-in codes, mailer or built-in providers on the server.

## Goals

- Remove credential storage, sign-in UI and email from every Mattrax server.
- Keep every identity provider in tenant configuration. The server never special-cases GitHub, Google or mattrax.app.
- Give people one Mattrax identity across mattrax.app, Mattrax Cloud and self-hosted servers. This is the groundwork for remote control later.
- Use one shared OIDC verifier for people (SSO) and workloads (CI).
- Self-hosted servers don't need mattrax.app if they configure their own identity provider.

This is a greenfield project with no users. Every change is a hard break with no backwards compatibility or migration code.

## Current state

- **Server credentials:** the `passkeys` and `logins` tables, `login.rs` (rate limits), `auth_ui.rs` (passkey and email-code handlers), `apps/mattrax/web/src/routes/{login,login-code,passkey}.tsx` and `lib/webauthn.ts`. Tests: `tests/login_register.rs` and `tests/auth_ui.rs`.
- **Server mail:** `mail.rs` and `mail/route.rs` exist only to deliver sign-in codes, through SMTP (`MATTRAX_SMTP_URL`), the log mailer or the Services outbox. Cloud's device-limit email goes through the outbox and doesn't use the mailer.
- **Server SSO:** `sso.rs` handles providers from tenant config (`tenant.sso.providers`) and server-wide env providers (`MATTRAX_OIDC_*`, `MATTRAX_SAML_*`, keys `env~...`). OIDC discovery and the JWKS are fetched on every login, and if no key matches the `kid` it falls back to the first key.
- **Server OAuth:** `oauth.rs` issues the server's own API tokens to the web UI, the CLI and third-party clients.
- **Tenant creation:** `handlers_tenants.rs:49` has three registration modes:
  - `Disabled`
  - `Admin`: needs `MATTRAX_ADMIN_TOKEN` and `owner_email`, and returns an owner OAuth grant.
  - `Open`: any signed-in account can create a tenant, with a limit per email. Mattrax Cloud uses this.

  The owner's email goes into `tenant_accounts`, so the owner has access before the first deployment.
- **Workload auth:** `oidc.rs` and `auth.rs:300-353`, GitHub Actions only, through `tenant.ci.github`.
- **Services:** Services accounts sign in with email codes. They own tenant links and billing.

## Design

### 1. Mattrax SSO on mattrax.app

mattrax.app becomes a standard OIDC provider at issuer `https://mattrax.app`, built on Better Auth's OAuth provider. See `SERVICES_BETTER_AUTH_PLAN.md` for the details.

- **A Mattrax server's `client_id` is its origin**, for example `https://mdm.acme.com`, `https://mattrax.internal.network` or `http://localhost:9005`.
  - mattrax.app builds the client from the origin and never fetches anything from the server, so private and loopback servers work.
  - The only allowed redirect URI is `{origin}/auth/sso/callback`.
  - There is no registration step.
- Every SSO provider uses one fixed callback, `/auth/sso/callback`. The provider is carried in the signed `state`.
- The ID token contains `sub`, `email`, `email_verified` and `name`, and is signed with ES256.
- It also contains `https://mattrax.app/orgs`: the IDs of the user's organisations that have a tenant link to this server. The server is identified by its `client_id`, which is its origin. An unlinked server gets an empty list, so a server never learns about organisations that aren't connected to it.
- It's free and doesn't need a tenant link.
- Origins must be `https`, on any host including private ones, or `http` on a loopback host (`localhost`, `127.0.0.1`, `[::1]`). Plain `http` to a non-loopback host is refused, so codes and tokens never cross a network unencrypted.

### 2. The server: only identity providers from tenant configuration

**Removed:**

- passkeys, email sign-in codes, the `passkeys` and `logins` tables, `login.rs`, the credential handlers in `auth_ui.rs`, the web routes and WebAuthn
- **All server email:** `mail.rs`, `mail/route.rs`, `mail/templates.rs` and its fixtures (`tests/fixtures/email`), `MATTRAX_SMTP_URL`, the log mailer, direct SES (`crates/aws/src/ses.rs`, `AWS_REGION` for email), the email outbox kind and `enqueue_email`. The `email` inline policy on the `mattrax-cloud-ec2` IAM role is removed by hand (documented in `apps/mattrax/cloud/README.md`). Today the server sends three things:
  - sign-in codes, removed with server credentials;
  - APNs certificate expiry reminders, which become tenant warnings in the web UI and `mttx` (see `SERVICES_BETTER_AUTH_PLAN.md` for emailing organisations);
  - the Cloud device-limit email, which Services sends to the organisation from the usage reports it already receives.

  The server couldn't address these emails anyway, because administrator rules mean it no longer has a list of administrator emails.
- server-wide env SSO providers (`MATTRAX_OIDC_*`, `MATTRAX_SAML_*`, `env~` keys, `env_providers`).

**Kept:**

- **The server's own OAuth authorization server, sessions and API tokens.** Signing in sends the browser to one of the tenant's providers, and the server then creates its own session and tokens. Only first-party clients: the web UI (cookie) and the CLI (device flow with DPoP). Third-party clients are dropped for now (`SERVER_SIMPLIFICATION_PLAN.md`).
  *Why:* providers differ by tenant, and accepting their tokens directly at the API would mean per-provider audiences, no DPoP and no immediate revocation.
- **SAML and OIDC providers in `tenant.sso.providers`.** Mattrax SSO is listed like any other OIDC provider:

  ```yaml
  tenant:
    sso:
      providers:
        - id: mattrax
          protocol: oidc
          oidc:
            issuer: https://mattrax.app
            client_id: https://mdm.acme.com
  ```

  A tenant that requires corporate SSO simply doesn't list Mattrax SSO. Nothing on the server treats it differently.
- **Providers only say how to sign in.** What a person or workload can do comes from `tenant.roles` and `tenant.access` (section 2a). `accounts:`, `allowed_domains`, `tenant.ci` and the per-provider `administrators`/`users` rules are removed.

### 2a. Roles and access (RBAC)

The tenant's configuration says what everyone can do. One list covers people signing in through SSO and workloads presenting OIDC tokens.

```yaml
tenant:
  roles:                                  # custom roles; administrator and self-enrollment are built in
    helpdesk: [devices:read, devices:manage]
    viewer: [deployments:read, devices:read, secrets:read, apns:read]
    ci: [deployments:write]               # all CI needs by default
  access:
    - role: administrator                 # everyone in the connected Mattrax organisation
      provider: mattrax
      claims: { "https://mattrax.app/orgs": org_123 }
    - role: administrator
      provider: entra
      claims: { groups: 6f1c…-it-admins }
    - role: helpdesk
      provider: entra
      email: alice@acme.com
    - role: self-enrollment               # anyone Entra signs in may enroll their own device
      provider: entra
    - role: ci                            # a workload token, not a person
      issuer: https://token.actions.githubusercontent.com
      claims: { repository_id: "123456789", ref: refs/heads/main }
```

**Permissions** are the existing fine-grained scopes:

- `deployments:read/write/approve` (approving activates the deployment; there is no separate promote)
- `secrets:read/write`
- `devices:read/manage`
- `apns:read/write`
- `tenants:write`, which covers deleting and restoring this tenant
- a new `devices:self-enroll`

There is one list, and there are no per-token scopes: a session can do whatever its person's roles allow.

**Built-in roles:**

- `administrator`: every permission.
- `self-enrollment`: `devices:self-enroll` only.

Custom roles are defined in `tenant.roles`. `mttx init` writes `viewer`, `helpdesk` and `ci` as editable examples.

**Access entries:**

- **Who it applies to:** each entry names exactly one of `provider` (a person signing in through that SSO provider) or `issuer` (a workload OIDC token, with an optional `audience` that defaults to `public_url`).
- **Narrowing it down:** optional `claims` (every listed claim must match: equal for strings, contains for arrays, decimal strings for numbers; SAML attributes count as multi-valued claims), `email` and `email_domain` (both checked against the verified email, without regard to case).
- **Defaults:** a `provider` entry with no narrowing applies to everyone that provider signs in. An `issuer` entry must have `claims`, because an issuer on its own trusts every token it signs (every GitHub repository, for example).
- **Roles:** `role`, or `roles: [...]`. A caller's permissions are the union over every entry that matches.

**What a person can do follows from their permissions:**

| Permissions | Can |
|---|---|
| Any permission other than `devices:self-enroll` | Sign in to the web UI and CLI, limited to those permissions. This is what makes someone an **Administrator** |
| Only `devices:self-enroll` | Self-enroll their own devices, and nothing else. This is a **User** |
| None | Neither sign in nor enroll. Sign-in is refused at the callback |

**Workloads** get exactly the permissions their entries grant. The system is generic and left to the tenant's administrator. Guidance is in examples and validation, not hard rules:

- The examples and `mttx init` give CI only `deployments:write`.
- `mttx validate` warns when a workload entry grants `deployments:approve`, `secrets:write` or `tenants:write` ("a workload can then change devices without a person approving").

**Validation:** role names are unique and mustn't shadow built-ins, permissions must be known, every entry's provider must exist, and issuers must use `https`. `mttx validate` also warns when a provider that signs in anyone (Mattrax SSO, or Google set to External) has an entry with no narrowing.

**Matching** is implemented once in `oidc.rs` and used for sessions and workload tokens.

**When rules are checked:**

- At sign-in, the server stores the provider, `sub`, the verified email and a snapshot of the claims in the session.
- On every request, the session's snapshot is checked against the *current* `tenant.access` and `tenant.roles`. Changing a role, an entry or a provider takes effect immediately.
- **Rechecking with the IdP.** An ID token is a snapshot from the moment of sign-in, and the IdP doesn't tell the server when it changes. So the server asks again:
  - At sign-in it requests `offline_access` and stores the IdP's refresh token, encrypted, with the session.
  - When a request arrives and the claims are more than 5 minutes old, the server uses the refresh token to get a fresh ID token, then re-evaluates access against those claims.
  - The refresh runs once per session at a time, because IdPs rotate refresh tokens and a second concurrent refresh would fail.
  - If the refresh is refused (the user was removed or disabled, or the grant was revoked) or the person no longer has any permission, the server revokes the session and all of its API tokens.
  - If the IdP can't be reached, the request fails with 503 rather than continuing on stale claims.
- **Providers that can't be rechecked.** SAML has no refresh mechanism, and some OIDC IdPs don't issue refresh tokens. For these, the session lasts at most `max_session_age` (set per provider, default 12 hours). After that the person signs in again, and the CLI reopens the browser.
- **Group claims.** Some IdPs leave groups out of tokens. Entra, for example, sends a "groups overage" pointer once a user is in more than 200 groups. Rules can only match claims the IdP actually sends. The guide covers configuring each IdP's groups claim.
- Mattrax SSO puts the organisation claim in refreshed ID tokens and in UserInfo, so removing someone from an organisation on mattrax.app takes effect on that server within 5 minutes.

**Actors.** Audit records `Actor::Person { provider, subject, email }` (replacing `Actor::Account`) or `Actor::Workload { issuer, subject, claims }` (replacing `Actor::Github`). Email alone is no longer the identity.

*Why:* access is managed where people already are (a Mattrax organisation, a directory group, or a short list in the repository), with fine-grained roles where needed. The server only evaluates claims. It knows nothing about organisations, mattrax.app or GitHub.

### 2d. Enrollment through roles

Self-enrollment needs `devices:self-enroll`. The one-time enrollment links and the Apple enrollment code are removed.

- **Android:** the work-email flow stays (the app discovers the server from the email domain, the person signs in through the tenant's IdP and approves). Device-owner provisioning (QR/NFC) carries only the server and tenant in its extras, and then runs the same sign-in on the device. Enrollment tokens aren't needed. The approval uses the same `/approvals/:id` page as CLI sign-in.
- **Apple:** the profile download page (a web UI route, `/enroll/apple?tenant=…`) asks the person to sign in, checks `devices:self-enroll` and serves a profile with a single-use SCEP challenge tied to that person.
- **Shared or kiosk devices:** an administrator (who has every permission) signs in on the device and enrolls it.
- **The enrolled device records the person** (provider, `sub`, email) as its user.
- **Removed:**
  - `mttx enrollment create` and `mttx enrollment show`. The DNS record for the work-email flow moves to `mttx validate` output and the web UI.
  - `POST /tenants/:tenant/enrollments`, the `enrollments:create` permission, and the `enrollment_tokens` and `apple_enrollments` tables.
  - `tenant.apple.enrollment.code` and `token_ttl_minutes`.
  - The "enroll with a link" sections of the docs.

### 2a-ii. Sessions: one per identity provider, lifetime tied to the IdP

The API can't accept IdP tokens directly:

- Google access tokens only work with Google APIs.
- Entra access tokens are for Microsoft Graph unless the customer registers a separate API app.
- ID tokens aren't API credentials: they last about an hour and carry no scopes.
- SAML has no tokens at all.
- The CLI would need a registration in every IdP and would hold unbound refresh tokens.

So the server keeps a thin session that the IdP controls.

- **A session is a small row** identified by its identity: `issuer` and `client_id` (for SAML, the IdP entity ID), plus `sub`. It also holds the verified email, a claims snapshot, the granted scopes, `claims_checked_at`, the encrypted IdP refresh token (if any), and the **origin** (`origin_tenant_id`, `origin_provider_id`): the tenant provider it was created through. Web sessions and API tokens (DPoP) all belong to a session.
- **A session works in every tenant on the server that trusts the same identity provider.** A tenant accepts a session when one of its providers has the same issuer and `client_id`. Its `tenant.access` then decides what the person can do there, on every request. Nothing about the session is tenant-specific.
  - *Mattrax Cloud:* every tenant uses Mattrax SSO with the same issuer and `client_id`, so one sign-in covers all of a person's tenants, in the browser and in `mttx`.
  - Different Entra or Google app registrations are different identities, and need their own sign-in.
  - A tenant that copies another tenant's provider entry gains nothing: it can't get tokens from that IdP, and a session only reaches a tenant when the person's own client sends it there.
- **Only the origin refreshes the session.** The claims recheck uses the origin tenant's provider config (secret, `authorization_params`). Another tenant's provider entry, perhaps with a wrong secret, never refreshes or revokes it. If the origin tenant removes that provider or is deleted, the session ends, and the next sign-in is one click while the IdP session is alive.
- **Scope mismatch.** If a tenant's provider asks for scopes the session wasn't granted, its access entries that need the missing claims don't match, and the client signs in again through that tenant, creating a second session. Mattrax SSO always asks for the same scopes, so this doesn't happen on Cloud.
- **Finding a tenant.** The server doesn't list a session's tenants, because that would evaluate every tenant's access rules (on Cloud, every tenant uses Mattrax SSO). A tenant is reached through its URL, `mttx` (`tenant.id` in `mattrax.yaml`) or the Cloud Services dashboard, which knows the organisation's tenant links.
- **A session is its own credential.** It holds the one secret the client presents: a cookie for the browser, or a DPoP-bound token for `mttx`. There are no third-party OAuth clients for now. There is no separate token table (`SERVER_SIMPLIFICATION_PLAN.md`).
- **The session lasts as long as the IdP grant.** The server has no idle or absolute expiry of its own. The claims recheck (section 2a) refreshes every 5 minutes, and if the refresh fails or the rules stop matching, the session and all its tokens are revoked. Signing out or being disabled at the IdP takes effect within 5 minutes. `max_session_age` (default 12 hours) applies only to SAML and to IdPs that issue no refresh token.
- **Signing out** revokes the session and its tokens, which ends access to every tenant that uses that identity provider. It doesn't sign the person out of the IdP.
- **CLI credentials** are stored machine-wide in `credentials.json` as a list per server, never by directory or repository. `mttx` tries each stored credential for the server, usually just one, and moves on when the tenant answers `401 no-matching-provider`. If none works, it signs in. The client never needs to understand providers. `mttx auth logout` lists the server's sign-ins.
- **The browser holds one session per server.** Signing in through a different identity provider replaces the cookie. On Cloud, everyone uses Mattrax SSO, so the dashboard switches tenants without signing in.
- **`authorization_params`** on each OIDC provider is a generic map added to the authorize request. For example, Google needs `access_type: offline` and `prompt: consent` to issue a refresh token, because it ignores `offline_access`. This keeps the server provider-agnostic.

**Removed:**

- the `tenant_accounts` and `deployment_accounts` tables;
- `tenant_list_for`, `tenant_get_for` and `tenant_accounts_list`;
- the email parameter on `tenant_delete` and `tenant_restore` (authorisation comes from the Administrator caller);
- the per-deployment account list that `activate` writes;
- the test `activating_a_deployment_replaces_tenant_accounts`.

The lockout check evaluates the new configuration's rules against the approver's session. Listing tenants (`GET /tenants`) is only for admin-token callers.

**Common providers** (all handled by generic configuration; the guide documents each):

| Provider | Refresh | Useful claims for administrator rules |
|---|---|---|
| Mattrax Cloud Services | `offline_access` | `https://mattrax.app/orgs`, `email` |
| Entra ID | `offline_access` | `groups` (assign groups to the app to avoid the overage at 200 groups), `roles`, `email` |
| Google Workspace | `authorization_params: { access_type: offline, prompt: consent }` | `hd` (the Workspace domain), `email`. Google doesn't put groups in tokens |

### 2b. No service outbox

Cloud Services errors go straight back to the user (`AGENTS.md`). After email is gone, the outbox's only job is APNs CSR signing, which becomes a synchronous signed call during the administrator's flow. On failure the UI and `mttx` show "Mattrax Cloud Services is having an issue, try again". A lapsed subscription gets its own message.

Removed: the `service_outbox` table, `ServiceOutboxKind`, the outbox worker, payload encryption, the `expired` APNs request state and `mttx services retry`.

### 2c. Stateless server

*(Folded in from the former `STATELESS_SERVER_PLAN.md`, minus the parts this plan deletes: sign-in and email-code limits, passkey challenges, email caps and Cloud `Runtime` columns.)*

**Goal:** any number of `mattrax serve` replicas against one MySQL depot and S3 behave like one replica.

- A restart or deploy doesn't reset limits, reopen replay windows or repeat run-once work.
- IP limits can't be bypassed by sending a header.
- No new dependencies. The depot is the only shared state.

**What survives after this plan, and what replaces it:**

| State | Today | After |
|---|---|---|
| SAML replay markers | `OAuthService::sso_replays` (in memory) | `ephemeral_values` |
| OAuth `register` rate limit | in-memory `RateLimiter` | depot rate limiter |
| `client_ip` | first `X-Forwarded-For` value (client-controlled) | socket peer or `MATTRAX_CLIENT_IP_HEADER` |
| Per-session IdP claim refresh (new) | n/a | `LeaseGuard` keyed by session |
| Heartbeat (new) | n/a | `LeaseGuard` plus a last-run row |
| OAuth client cache, JWKS cache | in memory | unchanged (self-rebuilding caches) |

**1. Client IP** (`auth.rs`, `serve.rs`, `state.rs`). This is a security fix even with one replica.

- Expose the peer `SocketAddr` as a request extension in `ruse_hyper::serve`. This is an upstream `ruse-hyper` release and has to land first.
- `MATTRAX_CLIENT_IP_HEADER` is unset by default.
  - Unset: use the peer address and ignore every forwarding header.
  - Set: read only that header, which the proxy must overwrite: `CloudFront-Viewer-Address`, `CF-Connecting-IP` or `X-Real-IP`. Accept a bare IP, `ip:port` or `[ipv6]:port`. If it is missing or can't be parsed, return `400` rather than falling back.
- Never use an `"unknown"` key. Key IPv6 addresses by their `/64`.
- `analytics.rs` forwards the resolved client IP instead of passing through `X-Forwarded-For`.
- Mattrax Cloud, in this order:
  1. Switch CloudFront's origin request policy to `AllViewerAndCloudFrontHeaders-2022-06`.
  2. Set `MATTRAX_CLIENT_IP_HEADER=CloudFront-Viewer-Address`.
  3. Update `apps/mattrax/cloud/README.md`.

**2. Depot rate limiter.** Fixed windows aligned to the epoch: `window = floor(now / secs)`.

- `CREATE TABLE rate_limits ("key", window_start, expires_at, count, PRIMARY KEY ("key", window_start))`, with an index on `expires_at`, in both `0001_init.sql` files.
- `rate_limit_hit` is one atomic upsert that returns the count:
  - SQLite: `ON CONFLICT … DO UPDATE … RETURNING`.
  - MySQL: `ON DUPLICATE KEY UPDATE count = LAST_INSERT_ID(count + 1)`.
- Requests over the limit still increment the count. `Retry-After` is the time until the window ends.
- If the depot is unavailable, fail closed with `503`.
- Keys are prefixed with the limit name. Keys over 200 bytes are hashed with SHA-256.
- `rate_limit_purge` runs hourly from `purge::run`.
- `login.rs` is deleted. `rate_limit.rs` serves the remaining callers (OAuth `register`, plus the SSO and link endpoints if they need limits).

**3. Short-lived values.**

- `CREATE TABLE ephemeral_values (kind, "key", value NULL, expires_at, PRIMARY KEY (kind, "key"))`.
- Operations: `ephemeral_insert_if_absent`, which replaces an expired row; `ephemeral_take`, an atomic delete that returns the value; and `ephemeral_purge`.
- SAML replay uses kind `saml-assertion` with key `{idp_entity_id}:{assertion_id}`. It expires at `NotOnOrAfter` + 60s, with `STATE_TTL_SECONDS` as the minimum.
- Remove `sso_replays` from `OAuthService`. `ExpiringMap` stays, for `OAuthService::cache` only.

**4. Run-once work.**

- The heartbeat uses `LeaseGuard::try_acquire(…, "services", "heartbeat", …)` and a last-run row, so the cadence holds across replicas.
- IdP claim refresh uses a lease keyed by session, because refresh tokens rotate.

**5. Docs.** A new "Running more than one replica" section in `docs/self-hosting.md`:

- it needs MySQL and S3 (SQLite and filesystem storage mean a single replica);
- a load balancer is a proxy, so it needs `MATTRAX_CLIENT_IP_HEADER`;
- no sticky sessions are needed.

`docs/` changes need approval, which is given by approving this plan.

**Verification:**

- One test builds two `ApiState`s on the same depot and checks that a rate limit, a SAML replay and a claim-refresh lease hold across them.
- Depot tests for the new methods run against SQLite and MySQL.
- Grep: no `Mutex<HashMap`, `HashSet` or `ExpiringMap` remains in `api-backend` other than the two caches.

### 3. Creating tenants

Without server accounts, a new tenant has no identity provider until it has a configuration. So **every tenant starts with a genesis deployment**: a minimal configuration with the tenant name, at least one SSO provider, and an access entry that gives someone `administrator` through it. The server stores it as deployment 1 and makes it active straight away, with the creating caller as its approver. This replaces `tenant_accounts` and the "owner before first deployment" special case. `mttx init` writes the same configuration to `mattrax.yaml`, so the repository and the active deployment start out identical.

There is one creation endpoint, which always takes or builds a genesis configuration. What differs is who may call it.

**Self-hosted: setup key or admin token.**

- If `MATTRAX_ADMIN_TOKEN` is set, it authorises creation.
- If it isn't set and the server has no tenants, the server generates a one-time setup key on start and prints it to the console. It is consumed when the first tenant is created.
- `mttx init --setup-key …` sends a genesis configuration that the operator chose, usually their own SSO provider or Mattrax SSO. Then `mttx init` signs in through the genesis provider like any other sign-in. There's no special owner grant in the response. If the person already has a session for that provider on the server (always the case on Cloud), it is reused and no sign-in is needed.

**Linked tenants and Mattrax Cloud.** When the server's Cloud Services mode isn't `off`, a tenant is created through the "connect to Cloud Services" flow in `TENANT_FLOWS.md`. The person approves on mattrax.app and picks an organisation. The server then creates the tenant with genesis = Mattrax SSO plus an `administrator` entry for the organisation claim, and the link becomes active. On self-hosted servers the setup key or admin token is still needed to start. On Mattrax Cloud (`cloud` mode), a completed approval from Cloud Services, trusted through the platform key, authorises creation, and Cloud Services enforces per-account and per-organisation limits. `MATTRAX_REGISTRATION_ISSUER`, the registration-only session and the server's per-creator limit are removed.

*Why:* there is one creation flow, and every tenant has an identity provider from the moment it exists. The server still knows nothing about organisations. It trusts a signed approval and writes an access entry.

### 4. Recovery

- **Preventing lockout:** approving a deployment is refused if the approver's own session would lose `deployments:approve` under the new configuration. This extends today's "can't remove your own account" rule.
- **Break-glass:** the admin token authorises the normal deployment create and approve endpoints for any tenant, recorded as `Actor::Operator`. This is audited. The lockout check is skipped, because the operator is the one fixing a lockout. There are no grants, synthetic sessions or extra routes. It works the same on self-hosted servers and Mattrax Cloud, where Mattrax operates the server and holds the token.

### 5. Shared OIDC verifier

`api-backend/src/oidc.rs` serves SSO callbacks and workload tokens:

- it caches discovery and the JWKS per issuer for 10 minutes
- it refetches once on an unknown `kid`, with a cooldown
- it accepts only `https` issuers (`http://localhost` in debug builds)
- it accepts RS256 and ES256
- `verify(token, issuer, audiences) -> Claims` checks `iss`, `aud`, `exp` and `nbf`

The SSO callback adds nonce and `email_verified` checks on top. The first-key fallback is removed. There is no private or loopback address filtering in this change.

### 6. Workload OIDC

Workload trust is part of `tenant.access` (section 2a), as entries with `issuer` instead of `provider`. There is no separate `tenant.oidc`.

**Every request with a non-`mttx_` bearer token:**

1. Decode the token without verifying it and read `iss`.
2. Keep the active configuration's access entries for that issuer. If none are left, return 401, without fetching anything.
3. Verify the token against the issuer's keys and the entry's audience. If verification fails, return 401.
4. Take the union of roles over the matching entries. If there are none, return 403 `not-allowed`.
5. Check the endpoint's permission. If it's missing, return 403 `insufficient-permission`.

**CLI token sources, in order:** the stored credential, then GitHub Actions (`ACTIONS_ID_TOKEN_REQUEST_URL`, `audience=<server>`), then `MTTX_OIDC_TOKEN`. `mttx validate` gives GitHub-aware hints, such as pinning `repository_id`.

### Concepts (`AGENTS.md`)

See `AGENTS_PLAN.md`. In summary:

- Administrator and User are redefined by permissions.
- **Role** and **Permission** are new concepts.
- **Access entry** is described under Role.
- Mattrax account and Organisation are added.
- The enrollment wording drops links and codes.

## Implementation order

1. **Shared verifier:** `oidc.rs`, with SSO moved onto it.
2. **RBAC and workload OIDC:** `tenant.roles`, `tenant.access`, the shared matcher, permission checks on every endpoint, `Actor::Person` and `Actor::Workload`, CLI token sources, and tests with a local issuer.
3. **Mattrax SSO in `apps/landing`:** rename Services account to Mattrax account.
4. **Genesis tenant creation:** genesis deployments, the setup key, creation through the Cloud Services flow (`TENANT_FLOWS.md`), remove the registration modes and `tenant_accounts`, and remove `accounts:`.
5. **Sessions and recovery:** per-identity sessions tied to the IdP grant, origin-only refresh, sessions as their own credential (`api_tokens` merged in), removal of `tenant_accounts` and `deployment_accounts`, the lockout check on approval, and admin-token break-glass.
0. **Client IP** (2c step 1) can land first: it needs the `ruse-hyper` release and the CloudFront change first.
6. **Outbox and state:** synchronous APNs signing and outbox removal (2b), then the depot rate limiter, `ephemeral_values` for SAML, and leases (2c steps 2–5).
7. **Enrollment through roles** (section 2d): self-enrollment checks, and removal of enrollment links, tokens and the Apple code.
8. **Remove server credentials:** passkeys, email codes, mailer, env providers, related tables, UI and tests. The login page lists the tenant's providers.
9. **Docs and concepts:** `AGENTS.md`, `docs/guide.md`, `docs/self-hosting.md`, `mdm/mattrax.yaml`.

Steps 1 and 2 stand on their own and can land first. `SERVER_SIMPLIFICATION_PLAN.md` lists the resulting schema and API changes and how they line up with these steps.

## Out of scope

- Filtering private and loopback addresses for OIDC and SSO fetches.
- Glob or pattern matching on claims.
- Remote control.

## Open questions

None at the moment.
