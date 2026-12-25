# Tenant creators

Status: implemented on `oscar/o/tenant-creators` (draft PR)
Date: 2026-12-25

## Why

Two problems with how a person reaches a Mattrax server:

- **The server-level sign-in provider.** `/login`, `MATTRAX_SSO_*` and `MATTRAX_LOGIN_CLAIM` exist mainly so someone can create a tenant. They add a second kind of session (`via_server`), a second provider namespace (`provider: server`) and Cloud-specific branches.
- **The CLI holds one session per server.** A server with tenants on different providers needs a sign-in for each, and the second replaces the first. A Mattrax account has to sign in again on every server.

## The model

- **Tenant creation is one request.** `POST /tenants` carries the operator's **setup secret** or a **creation grant**: a short-lived ES256 JWT Cloud Services signs for a Mattrax account. No session is involved.
- **Who may create tenants** is `MATTRAX_TENANT_CREATORS`, a comma-separated list of:
  - `services`: Cloud Services may grant creation to any Mattrax account. Needs Cloud Services on.
  - `mattrax:email=<email>`, `mattrax:email_domain=<domain>`, `mattrax:subject=<sub>`: Cloud Services may grant creation to the Mattrax accounts these name. Needs Cloud Services on.
  - `secret:<sha256 hex>`: the SHA-256 of an operator's setup secret. `mttx setup-secret` makes a random secret, prints it once and prints this entry; nothing is stored locally, and the server only ever holds the hash.
  - `none` alone: tenant creation is off (`403 tenant-creation-off`). It can't be combined with other entries (startup error).
  - A Cloud Services grant from any other account is refused with `403 creator-not-allowed`.
  - Unset or empty is a startup error. Mattrax Cloud sets `services`.
  - One pure function, `TenantCreators::resolve`, turns the setting and whether Cloud Services is on into the creators or a startup error.
- **Mattrax SSO is a built-in tenant provider named `mattrax`**, available to every tenant when Cloud Services is on. `provider: mattrax` replaces `provider: server` in `tenant.access`. Its identity is issuer the Cloud Services URL, audience `MATTRAX_PUBLIC_URL`. It's the only provider that signs in without a tenant, because it isn't owned by one.
- **There is no server provider.** `MATTRAX_SSO_*`, `MATTRAX_LOGIN_CLAIM`, `via_server`, `server` session origins and `TenantCreatorLayer` are deleted.

### Setup secrets and creation grants

| | Setup secret | Services grant |
|---|---|---|
| Made by | `mttx setup-secret`; its hash goes in `MATTRAX_TENANT_CREATORS` | Cloud Services' JWKS (the Mattrax SSO signing keys) |
| Checked by | SHA-256 of `setup_secret`, compared in constant time with every `secret:` hash | `alg: ES256`, `typ: mattrax-tenant-grant+jwt`, `kid` from the JWKS, `iss` the Cloud Services URL, `aud` the server's public origin, `tenant_id`, `exp - iat` at most 600 s, `server_key` this server's key ID, `sub`, `email`, `email_verified` |
| Genesis | `config` in the request is required | `config` optional; default grants `administrator` to `provider: mattrax, subject: <sub>` |
| Creator recorded as | provider `setup-secret`, subject = the secret's SHA-256 hex | provider = the `mattrax` identity, subject = `sub` |

- A setup secret works on every server that lists its hash and never expires; the operator rotates it by changing `MATTRAX_TENANT_CREATORS`.
- `typ` keeps an ID token (which also has `aud` = the server) from ever being accepted as a grant, and a grant from being accepted as an ID token.
- A replayed grant is harmless: `tenant_id` is bound, and creation is idempotent for the same creator.
- `POST /tenants` body: `{tenant_id, name, grant | setup_secret, config?}`; exactly one of `grant` and `setup_secret` (`401 invalid-grant` otherwise, and for a secret the server doesn't list). `config` is a resolved configuration (the same JSON a deployment carries) with no secrets or files, `tenant.id` equal to `tenant_id`. It's validated and compiled like any deployment, and must have at least one `administrator` access entry.
- `GET /api/v1/health` reports `tenant_creation: {services: bool, any_account: bool, secret: bool}`. `secret` tells "off" from "setup secret only".

### Sessions from a Mattrax account

- `mttx` presents a Mattrax SSO ID token (issuer the Cloud Services URL, audience `MATTRAX_PUBLIC_URL`) directly as `Authorization: DPoP <token>` with a DPoP proof. The token's `cnf.jkt` must be the proof key's thumbprint. The server treats it as a sign-in through `mattrax` whose claims were checked at `iat`; nothing is stored.
- The token lives 5 minutes. Once it expires the server answers `session-expired` naming `mattrax`, and `mttx` asks Cloud Services for a fresh one.
- The server forwards each such token to Cloud Services (`signed_in`) once, keyed by the token's hash in the depot until it expires.

### Mattrax Cloud Services (`apps/landing`)

- **CLI sign-in:** Better Auth `deviceAuthorization` and `bearer` plugins, client ID `mttx`, approval page `/services/device`.
- **`POST /services/api/id-token {audience}`** (account session and a DPoP proof for that URL): an ID token for `aud` = a server origin, 5 minutes, the same claims and keys as Mattrax SSO, plus `cnf.jkt` = the proof key's thumbprint.
- **`POST /services/api/tenant-grants {server_key, tenant_id}`** (account session, verified email): a services grant for the server with that key ID, from its health endpoint. `aud` is the origin that key last reported.
- **`GET /services/tenant-grant?server_key&tenant_id&name`**: the browser flow. After sign-in it always redirects to `<key's origin>/new#grant=<jwt>&tenant_id=<id>&name=<name>`; there is no `return_to`, so the page can't be used to send a grant anywhere but that server's `/new`.

### `mttx`

- **Credentials are keyed by server and provider identity.** One sign-in through a provider serves every tenant on that server that declares the same provider.
- **The Mattrax account is separate from any server.** `mttx auth login` signs in to Cloud Services once. For any server whose tenant offers `mattrax`, `mttx` gets an ID token for that server bound to a key made for the command, and presents it, with no browser.
- **Choosing a credential** for a tenant command: read the tenant's providers (`GET /auth/providers?tenant=`, which now includes each provider's `identity`), use a stored session through one of them, else the Mattrax account if the tenant offers `mattrax`, else ask the person to run `mttx auth login --server <url> --tenant <id>`.
- `mttx tenants list` merges what each stored session on the server can see, with the Mattrax account in place of a stored session through `mattrax`.
- `mttx setup-secret` prints a new setup secret and its `MATTRAX_TENANT_CREATORS` entry.
- `mttx init` presents the setup secret from `--secret` or `MATTRAX_SETUP_SECRET` (refusing early when the server lists no `secret:`), else asks Cloud Services for a grant when `services` is on, else asks for the secret when the terminal is interactive. With a setup secret it asks for the genesis provider and first administrator. After creating, it signs in to the tenant to prove the configuration works.
- The credentials file changes shape. Old files are discarded with a message to sign in again.

### Web UI

- `/login` without a tenant offers Mattrax SSO when Cloud Services is on, else explains that sign-in starts at the tenant's own `/login/<tenant>` link.
- `/new` shows "Continue with Mattrax" when Cloud Services is on, and runs the browser grant flow. When `any_account` is false, it adds a note that this works only if the operator named the account in `MATTRAX_TENANT_CREATORS`. When `secret` is true it also offers the setup secret: signed in with a Mattrax account, a form takes the secret and makes that account the first administrator; otherwise it shows the `mttx init --secret` instructions.

## Decisions to review

| Decision | Choice | Why |
|---|---|---|
| Unset or empty `MATTRAX_TENANT_CREATORS` | Startup error | Creators are always named. Mattrax Cloud sets `services`; `none` is the only way to turn creation off. |
| Who can create on a self-hosted server with Services on | Only the accounts the operator names (`services` for any account, or `mattrax:` entries) | Nothing is granted to every Mattrax account unless the operator writes `services`. Each grant's account is checked live through Cloud Services' `access`. |
| `none` combined with other entries | Startup error | An ambiguous setting is caught before anyone tries to create. |
| Single tenant on self-hosted | Not enforced | Whoever holds the setup secret decides. Nothing else needs to know. |
| Recovery when genesis locks everyone out | Not in this PR | `mttx init` signs in right after creating, so a broken genesis is noticed immediately. A setup-secret "break glass" deployment is a follow-up. |
| Grant transport | Body field `grant` | `Authorization: Bearer` means a token-provider identity on tenant routes. |
| `provider: server` | Renamed `provider: mattrax` | It only ever meant Mattrax SSO once env providers go. |
| Migration of the credentials file | None | Sign in again. |
| Lifetime of an account sign-in | The ID token's 5 minutes | Cloud Services rechecks the account each time it issues one. |
| OIDC sessions with no IdP refresh token | End once older than the 5-minute recheck, for every provider | One general rule in `check_origin`. Device-flow and browser sessions that hold a refresh token are unchanged. |
| Existing `provider: server` configurations and session rows | No migration | Pre-release. `server` is now an ordinary provider ID; old deployments fail validation until renamed. |
| Origin of a `mattrax` sign-in started from a tenant | `mattrax` | One session serves every tenant that names `mattrax`; the tenant is checked with its access rules at finish. An expired session names `mattrax`, not `<tenant>/mattrax`. |
| Who counts for "at least one administrator" | A narrowed `administrator` entry on `mattrax` or on any sign-in (non-token) tenant provider | Replaces "on the server provider" (`server-admin-required` → `sign-in-admin-required`). |
| Rules for `mattrax` entries | The same as any OIDC provider's: narrow by any of subject, claims, email or email domain (`access-not-narrowed` otherwise) | Cloud Services asks the server live, which matches the account's claims like any sign-in's. |
| `provider: mattrax` with Cloud Services off | Validation error `mattrax-unavailable` | The provider doesn't exist without Services. A tenant provider whose identity equals Mattrax SSO's is `provider-is-mattrax`. |
| Genesis configuration limits | No secrets (`genesis-secret`), no files (`genesis-file`), no Apple enrollment or policies (`missing-apns`) | None can exist before the tenant does. Invalid genesis is `422 invalid-config` with issues. |
| Genesis `tenant.id` | Filled in when absent, must equal `tenant_id` when present | Keeps `mttx`'s generated config simple. |
| Services grant claims | `sub`, `email`, `email_verified: true` and `server_key` required | The default genesis and the recorded creator need a verified account; `server_key` stops a grant for one server working on another. |
| `services` or `mattrax:` in `MATTRAX_TENANT_CREATORS` with Services off | Startup error | Misconfiguration is caught before anyone tries to create. |
| Cloud Services unreachable while verifying a services grant | `503 services-unavailable` | Matches the synchronous Cloud Services error rule. |
| Where the web UI finds the Cloud Services URL | The issuer in the `mattrax` provider's `identity` from `GET /auth/providers` | Already exposed (`oidc:{services_url}#{public_url}`), so health needs no new field. |
| Web UI after a browser creation | `/new?tenant=<id>`, the existing "Tenant created" page with the genesis `mattrax.yaml` and an "Open tenant" button | Keeps the step that moves the tenant into Git. |
| Web UI grant return check | The tenant ID is kept in `sessionStorage` before leaving; a returned grant for another ID isn't submitted | A crafted `/new#grant=…` link can't create a tenant the person didn't start. |
| `mttx auth login` with no options | Signs in to the Mattrax account, even inside a repository | Matches the spec's "no server → account". Signing in to a server takes `--server` (and `--tenant`, or the configuration's server with only `--tenant`). |
| Which stored session a tenant command uses | The first of the tenant's providers, in the server's order, with a stored session; the account is used only when none matches | Deterministic, and a provider-specific session wins over the account. |
| Key of an account sign-in | A software key made for the command, never stored | The ID token is short-lived and fetched per command, so there's nothing to keep. |
| Expired session that isn't from the account | Removed, then interactive commands run the device flow for the tenant and retry once; `mttx validate` skips server checks | Keeps the old "sign in again" behaviour without a stale session being chosen again. |
| A session that can't list in `mttx tenants list` | Skipped with a warning; the others still list | One expired provider shouldn't hide every other tenant. |
| Old credentials file | Reset on the first run with a note on stderr; hardware keys it named are deleted | "No migration", without leaving TPM keys behind. |
| Operator credential | A setup secret whose SHA-256 is in `MATTRAX_TENANT_CREATORS`; nothing stored by `mttx` | Replaces P-256 creator keys: no local key storage, and `mttx init` can't present a local key to a server (such as Mattrax Cloud) that never listed it. |
| Genesis with a setup secret | `mattrax` (when Services is on) or one OIDC provider with ID `sso` and no client secret (`mttx init` warns it must be a public client); one `administrator` entry narrowed by email or subject, chosen by the person | Genesis can't hold secrets. Subject is recommended for an OIDC provider, since email only matches when the IdP sends `email_verified: true`; email is the default for `mattrax`. |
| Proof after creating | `mttx init` signs in (stored, the account, or the device flow for the tenant) and needs at least one permission before writing the configuration | A genesis that locks everyone out is noticed before the repository is written. |
| Cloud Services URL in `mttx` | `https://mattrax.app`; `MATTRAX_SERVICES=off` turns the account off, and debug builds read `MATTRAX_SERVICES_URL` | Same settings as the server. |
| Which servers the account gets ID tokens for | Only a server whose `mattrax` identity has the account's Cloud Services URL as issuer (normalised) and the server's origin as audience | An ID token is never minted for a server that trusts another issuer or names another audience. |
| Device-flow bearer tokens | Full Mattrax account sessions; the approval page says the CLI gets full access | Scoping them is a follow-up. |
| Account email and sign-out | From Better Auth `GET /services/auth/get-session`; `mttx auth logout` calls `POST /services/auth/sign-out` and removes the account even if that fails | Uses Better Auth's own endpoints; nothing new on Cloud Services. |

## Follow-ups

- Setup token derived from `MATTRAX_SECRET_KEY` as the zero-configuration default.
- Setup secret as an audited recovery path.
- Scope device-flow bearer tokens. Today `mttx auth login` gets a full Mattrax account session, and the approval page says so; it should only be able to mint ID tokens and request grants.
