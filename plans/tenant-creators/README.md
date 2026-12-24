# Tenant creators

Status: implemented on `oscar/o/tenant-creators` (draft PR)
Date: 2026-12-25

## Why

Two problems with how a person reaches a Mattrax server:

- **The server-level sign-in provider.** `/login`, `MATTRAX_SSO_*` and `MATTRAX_LOGIN_CLAIM` exist mainly so someone can create a tenant. They add a second kind of session (`via_server`), a second provider namespace (`provider: server`) and Cloud-specific branches.
- **The CLI holds one session per server.** A server with tenants on different providers needs a sign-in for each, and the second replaces the first. A Mattrax account has to sign in again on every server.

## The model

- **Tenant creation is one signed request.** `POST /tenants` carries a **creation grant**: a short-lived ES256 JWT signed by a key the server trusts. No session is involved.
- **Who may create tenants** is `MATTRAX_TENANT_CREATORS`, a comma-separated list of:
  - `services`: Cloud Services may grant creation to any Mattrax account. Needs Cloud Services on.
  - `p256:<base64url>`: an operator's P-256 public key (65-byte uncompressed SEC1 point), made by `mttx creator-key create` (hardware-backed when available).
  - `none` alone: tenant creation is off (`403 tenant-creation-off`). It can't be combined with other entries (startup error).
  - Unset or empty: `services` when Cloud Services is on (Mattrax Cloud leaves it unset); a startup error with `MATTRAX_SERVICES_URL=off`, which must name a key or `none`.
  - A set value replaces the default completely: only `p256:...` means Cloud Services grants aren't accepted.
  - One pure function, `TenantCreators::resolve`, turns the setting and whether Cloud Services is on into the creators or a startup error.
- **Mattrax SSO is a built-in tenant provider named `mattrax`**, available to every tenant when Cloud Services is on. `provider: mattrax` replaces `provider: server` in `tenant.access`. Its identity is issuer `MATTRAX_SERVICES_URL`, audience `MATTRAX_PUBLIC_URL`. It's the only provider that signs in without a tenant, because it isn't owned by one.
- **There is no server provider.** `MATTRAX_SSO_*`, `MATTRAX_LOGIN_CLAIM`, `via_server`, `server` session origins and `TenantCreatorLayer` are deleted.

### Creation grants

| | Key grant | Services grant |
|---|---|---|
| Signed by | an operator key in `MATTRAX_TENANT_CREATORS` | Cloud Services' JWKS (the Mattrax SSO signing keys) |
| JWT header | `alg: ES256`, `typ: mattrax-tenant-grant+jwt`, `kid` = key ID | `alg: ES256`, `typ: mattrax-tenant-grant+jwt`, `kid` from the JWKS |
| `iss` | `key:<key id>` | `MATTRAX_SERVICES_URL` |
| `aud` | the server's public origin | the server's public origin |
| `tenant_id` | the tenant being created | the tenant being created |
| `iat`, `exp` | `exp - iat` at most 600 s | `exp - iat` at most 600 s |
| `sub`, `email`, `email_verified` | absent | the Mattrax account |
| Genesis | `config` in the request is required | `config` optional; default grants `administrator` to `provider: mattrax, subject: <sub>` |
| Creator recorded as | provider `creator-key`, subject = key ID | provider = the `mattrax` identity, subject = `sub` |

- The key ID is base64url (no padding) of SHA-256 over the 65-byte public key.
- `typ` keeps an ID token (which also has `aud` = the server) from ever being accepted as a grant, and a grant from being accepted as an ID token.
- A replayed grant is harmless: `tenant_id` is bound, and creation is idempotent for the same creator.
- `POST /tenants` body: `{tenant_id, name, grant, config?}`. `config` is a resolved configuration (the same JSON a deployment carries) with no secrets or files, `tenant.id` equal to `tenant_id`. It's validated and compiled like any deployment, and must have at least one `administrator` access entry.
- `GET /api/v1/health` reports `tenant_creation: {services: bool, keys: [key id]}`. Key IDs are public; `mttx` uses them to pick a local key.

### Sessions from a Mattrax account

- `POST /oauth/token` also accepts `grant_type=urn:ietf:params:oauth:grant-type:token-exchange` with `subject_token_type=urn:ietf:params:oauth:token-type:id_token`, a Mattrax SSO ID token (issuer `MATTRAX_SERVICES_URL`, audience `MATTRAX_PUBLIC_URL`) and a DPoP proof. It returns a DPoP-bound session through `mattrax`, exactly like the device flow's.
- The session has no IdP refresh token, so it ends when its claims are due for the 5-minute recheck. The CLI exchanges again; that is the recheck.

### Mattrax Cloud Services (`apps/landing`)

- **CLI sign-in:** Better Auth `deviceAuthorization` and `bearer` plugins, client ID `mttx`, approval page `/services/device`.
- **`POST /services/api/id-token {audience}`** (account session): an ID token for `aud` = a server origin, 5 minutes, the same claims and keys as Mattrax SSO.
- **`POST /services/api/tenant-grants {server, tenant_id}`** (account session, verified email): a services grant.
- **`GET /services/tenant-grant?server&tenant_id&name`**: the browser flow. After sign-in it always redirects to `<server>/new#grant=<jwt>&tenant_id=<id>&name=<name>`; there is no `return_to`, so the page can't be used to send a grant anywhere but the server's `/new`.

### `mttx`

- **Credentials are keyed by server and provider identity.** One sign-in through a provider serves every tenant on that server that declares the same provider.
- **The Mattrax account is separate from any server.** `mttx auth login` signs in to Cloud Services once. For any server whose tenant offers `mattrax`, `mttx` mints an ID token for that server and exchanges it for a session, with no browser.
- **Choosing a credential** for a tenant command: read the tenant's providers (`GET /auth/providers?tenant=`, which now includes each provider's `identity`), use a stored session through one of them, else exchange the Mattrax account if the tenant offers `mattrax`, else ask the person to run `mttx auth login --server <url> --tenant <id>`.
- `mttx tenants list` merges what each stored session on the server can see.
- `mttx creator-key create|list` manages local creator keys and prints the `MATTRAX_TENANT_CREATORS` value.
- `mttx init` signs a key grant when a local key's ID is in the server's `keys`, else asks Cloud Services for a grant when `services` is on. With a key grant it asks for the genesis provider and first administrator. After creating, it signs in to the tenant to prove the configuration works.
- The credentials file changes shape. Old files are discarded with a message to sign in again.

### Web UI

- `/login` without a tenant offers Mattrax SSO when Cloud Services is on, else explains that sign-in starts at the organisation's link.
- `/new` shows "Continue with Mattrax" when `services` creates tenants, and runs the browser grant flow. Otherwise it shows the `mttx init` instructions.

### Cloud Services links

- Links no longer create tenants. `Purpose::Create`, `return_to` on create and `CreateTenantResponse::AwaitingApproval` are deleted. Linking an existing tenant is unchanged. The services-simplify plan replaces links later.

## Decisions to review

| Decision | Choice | Why |
|---|---|---|
| Unset `MATTRAX_TENANT_CREATORS` | `services` with Cloud Services on; startup error with it off | Creation works out of the box when Cloud Services is on, and a Services-off server names its creator explicitly. `none` is the only way to turn creation off. |
| Who can create on a self-hosted server with Services on and the default | Any Mattrax account Cloud Services issues a grant for | Cloud Services grants for every account with a verified email. Restricting which accounts Cloud Services grants for (per server or organisation) is an open question for the owner. |
| `none` combined with other entries | Startup error | An ambiguous setting is caught before anyone tries to create. |
| Single tenant on self-hosted | Not enforced | Whoever holds a creator key decides. Nothing else needs to know. |
| Recovery when genesis locks everyone out | Not in this PR | `mttx init` signs in right after creating, so a broken genesis is noticed immediately. A creator-key "break glass" deployment is a follow-up. |
| Grant transport | Body field `grant` | `Authorization: Bearer` means a token-provider identity on tenant routes. |
| `provider: server` | Renamed `provider: mattrax` | It only ever meant Mattrax SSO once env providers go. |
| Claims on `mattrax` entries | Still allowed | The organisation claim stays until services-simplify. |
| Mattrax Cloud billing link on create | Dropped | Creation no longer links. Linking is a separate step until services-simplify replaces links. |
| Migration of the credentials file | None | Sign in again. |
| Session lifetime from exchange | Until the 5-minute recheck | Same rule as every OIDC session, with no refresh token to store. |
| OIDC sessions with no IdP refresh token | End once older than the 5-minute recheck, for every provider | One general rule in `check_origin` instead of an exchange-only branch. Device-flow and browser sessions that hold a refresh token are unchanged. |
| Existing `provider: server` configurations and session rows | No migration | Pre-release. `server` is now an ordinary provider ID; old deployments fail validation until renamed. |
| Origin of a `mattrax` sign-in started from a tenant | `mattrax` | One session serves every tenant that names `mattrax`; the tenant is checked with its access rules at finish. An expired session names `mattrax`, not `<tenant>/mattrax`. |
| Who counts for "at least one administrator" | A narrowed `administrator` entry on `mattrax` or on any sign-in (non-token) tenant provider | Replaces "on the server provider" (`server-admin-required` → `sign-in-admin-required`). |
| Claims on `mattrax` entries | Only `https://mattrax.app/orgs` (`mattrax-claim-not-allowed`) | Kept the existing server-entry rule. Every `mattrax` entry must narrow (`mattrax-entry-not-narrowed`). |
| `provider: mattrax` with Cloud Services off | Validation error `mattrax-unavailable` | The provider doesn't exist without Services. A tenant provider whose identity equals Mattrax SSO's is `provider-is-mattrax`. |
| Genesis configuration limits | No secrets (`genesis-secret`), no files (`genesis-file`), no Apple enrollment or policies (`missing-apns`) | None can exist before the tenant does. Invalid genesis is `422 invalid-config` with issues. |
| Genesis `tenant.id` | Filled in when absent, must equal `tenant_id` when present | Keeps `mttx`'s generated config simple. |
| Services grant claims | `sub`, `email` and `email_verified: true` required | The default genesis and the recorded creator need a verified account. |
| `MATTRAX_TENANT_CREATORS=services` with Services off | Startup error | Misconfiguration is caught before anyone tries to create. |
| Cloud Services unreachable while verifying a services grant | `503 services-unavailable` | Matches the synchronous Cloud Services error rule. |
| Link approver check | A requester signed in through `mattrax` must approve as the same subject | Replaces the `via_server` Mattrax SSO check; `Purpose` is gone. |
| Where the web UI finds the Cloud Services URL | The issuer in the `mattrax` provider's `identity` from `GET /auth/providers` | Already exposed (`oidc:{services_url}#{public_url}`), so health needs no new field. |
| Web UI after a browser creation | `/new?tenant=<id>`, the existing "Tenant created" page with the genesis `mattrax.yaml` and an "Open tenant" button | Keeps the step that moves the tenant into Git. |
| Web UI grant return check | The tenant ID is kept in `sessionStorage` before leaving; a returned grant for another ID isn't submitted | A crafted `/new#grant=…` link can't create a tenant the person didn't start. |
| `mttx auth login` with no options | Signs in to the Mattrax account, even inside a repository | Matches the spec's "no server → account". Signing in to a server takes `--server` (and `--tenant`, or the configuration's server with only `--tenant`). |
| Which stored session a tenant command uses | The first of the tenant's providers, in the server's order, with a stored session; the account is exchanged only when none matches | Deterministic, and a provider-specific session wins over the account. |
| Keys of exchanged sessions | The first exchange makes a key (hardware when available); later exchanges for the same server reuse it | Avoids making a hardware key every 5 minutes. |
| Expired session that isn't from the account | Removed, then interactive commands run the device flow for the tenant and retry once; `mttx validate` skips server checks | Keeps the old "sign in again" behaviour without a stale session being chosen again. |
| A session that can't list in `mttx tenants list` | Skipped with a warning; the others still list | One expired provider shouldn't hide every other tenant. |
| Old credentials file | Reset on the first run with a note on stderr; hardware keys it named are deleted | "No migration", without leaving TPM keys behind. |
| Creator key storage | `creator-keys.json` beside `credentials.json`, mode 0600, hardware-backed unless `--software` | Same rules as DPoP keys. |
| Key grant lifetime from `mttx` | 300 s | Well inside the server's 600 s cap. |
| Genesis with a creator key | `mattrax` (when Services is on) or one OIDC provider with ID `sso` and no client secret (`mttx init` warns it must be a public client); one `administrator` entry narrowed by email or subject, chosen by the person | Genesis can't hold secrets. Subject is recommended for an OIDC provider, since email only matches when the IdP sends `email_verified: true`; email is the default for `mattrax`. |
| `mttx init` resume | The pending file records the creator (key ID or `services`) and the genesis answers; a resume must use the same creator. Pending files from older `mttx` must be abandoned | Creation is idempotent only for the same creator. |
| Proof after creating | `mttx init` signs in (stored, exchanged, or the device flow for the tenant) and needs at least one permission before writing the configuration | A genesis that locks everyone out is noticed before the repository is written. |
| Cloud Services URL in `mttx` | `MATTRAX_SERVICES_URL`, default `https://mattrax.app`, `off` turns the account off | Same variable as the server. |
| Which servers the account exchanges for | Only a server whose `mattrax` identity has the account's Cloud Services URL as issuer (normalised) and the server's origin as audience | An ID token is never minted for a server that trusts another issuer or names another audience. |
| Device-flow bearer tokens | Full Mattrax account sessions; the approval page says the CLI gets full access | Scoping them is a follow-up. |
| Mattrax Cloud tenants created without a link | Unbilled until services-simplify | Creation no longer links; per-tenant billing comes with services-simplify (follow-up). |
| Account email and sign-out | From Better Auth `GET /services/auth/get-session`; `mttx auth logout` calls `POST /services/auth/sign-out` and removes the account even if that fails | Uses Better Auth's own endpoints; nothing new on Cloud Services. |

## Follow-ups

- Setup token derived from `MATTRAX_SECRET_KEY` as the zero-configuration default.
- Creator key as an audited recovery path.
- Claiming a self-hosted server through Cloud Services.
- services-simplify: connection, access index, per-tenant billing.
- Scope device-flow bearer tokens. Today `mttx auth login` gets a full Mattrax account session, and the approval page says so; it should only be able to mint ID tokens and request grants.
- Mattrax Cloud tenants created without a link are unbilled until services-simplify bills them per tenant.