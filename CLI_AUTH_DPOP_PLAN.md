# CLI Authentication Plan

Status: ready for implementation
Note: parts are superseded by `SERVER_SIMPLIFICATION_PLAN.md` and `OIDC_PLAN.md`: DPoP for every client, tokens that live as long as their session rather than a 30-day sliding expiry, polling-only CLI sign-in, generic workload OIDC, `api_tokens` merged into `sessions` (the thumbprint goes in `sessions.jkt`), no owner grant from `POST /tenants`, `DELETE /session` instead of `/oauth/revoke`, and no third-party OAuth clients or token scopes.
Date: 2026-12-22

## Goals

- Self-hosting is first-class. The target server comes only from configuration, never from CLI flags or environment variables.
- One repository can deploy to more than one environment (for example staging and production).
- A CLI credential copied off the machine (from `credentials.json`, a backup or a log) can't be used anywhere else.
- CI outside GitHub Actions can deploy without a long-lived bearer token.
- Keep the implementation as small as possible.

This is a greenfield project with no users. Every change is a hard break with no backwards compatibility or migration code. Schema changes edit `0001_init.sql` in `crates/depot-sqlite` and `crates/depot-mysql` directly.

## Decisions

### Target selection

**Configuration is the only source of the target.** `tenant.server` and `tenant.id` come from the selected config file, and a missing `tenant.server` still means Mattrax Cloud. Every command that talks to a server needs a config file. The `CLOUD_URL` fallbacks used when there is no config at all are removed (`apps/mttx/src/commands.rs` `server_url`, `deployment export`). `mttx auth login|logout|status` lose `--server`/`--url`, the `--tenant` flags (`deployment`, `tenant`, `services`) are removed, and there is no `MTTX_SERVER`.
*Why:* one source of truth, so a command can never target a server other than the one its configuration names.

**Environments are config files.** A base file holds policies, software and groups. Each environment has its own file that `extends` the base and sets `tenant.server` and `tenant.id`.
*Why:* this is configuration as code with the existing `extends` mechanism, and it adds no new concept. `extends` already resolves paths relative to the file that contains it (`crates/client/src/config.rs`).

**A global `--config <path>` selects the file.** Without it, the CLI discovers `mattrax.yaml` from the current directory as it does today. The selected path feeds both `config_file::load_metadata`/`load_path` and `mttx_config::resolve`, so every command, including `auth`, `validate` and `deployment create`, reads the same file. The positional path arguments on `validate` and `init` are removed.
*Why:* one way to select the file, and one directory can deploy to several servers (`mttx --config staging.yaml deployment create`).

**`mttx init` writes exactly the `--config` path** (default `./mattrax.yaml`). It errors only if that file already exists, and writes `AGENTS.md` into the file's directory. `init` is the one command without a config: it asks for the server, creates the tenant there and writes the server into the new file. It doesn't add `extends`; to use a base, add the line yourself.
*Why:* this lets you bootstrap an environment file next to an existing base.

**Credentials stay keyed by server URL, with one account per server.**
*Why:* environments on different servers already get separate logins. Two environments on the same server share a login, which is fine because one account can be listed in both tenants.

**Superseded (`OIDC_PLAN.md` §2a-ii):** each server holds a list of logins, machine-wide. `mttx` tries them in turn, and each is reused by every tenant that trusts its identity provider. The `POST /tenants` owner grant is removed: `init` signs in normally.

### Token binding (DPoP, RFC 9449)

**The server verifies proofs and nothing else.** It doesn't know whether a key is hardware-backed, and there is no attestation.
*Why:* where the key is stored is the client's choice.

**Binding is a property of each token, decided when it's issued.**

- If the request that issues a token carries a `DPoP` proof, the token is bound to that key's thumbprint. This covers the authorization code exchange, the device code exchange and the admin-token `POST /tenants` owner grant. The thumbprint is stored in a new `api_tokens.jkt` column.
- A bound token is only accepted as `Authorization: DPoP <token>` with a valid proof. A bound token sent as `Bearer` is rejected.
- If the request carries no proof, the client gets a bearer token exactly as today.

*Why:* there is no per-client enforcement to build, and third-party OAuth clients without DPoP keep working. Checking `client_id` wouldn't be a real security boundary anyway, because any client can claim it.

**A bound token is a single access token with a 30-day sliding expiry and no maximum lifetime.** `create_oauth_session` takes the optional `jkt`. When it's present, it stores it, sets the access expiry to 30 days and skips refresh issuance. The code exchange, the device exchange and `issue_cli_grant` all build their response from that. A bound exchange never issues a refresh token, whatever scopes are requested, and the CLI stops requesting `offline_access`. The token response has `token_type: "DPoP"` and a 30-day `expires_in`. `token_authenticate` already updates `last_used_at` at most once a minute. `token_authenticate` gains the proof's key thumbprint as an argument. It returns nothing when a bound token's `jkt` doesn't match (or is missing), or when a proof comes with an unbound token. Only after a successful match on a bound token does it push both `api_tokens.expires_at` and `sessions.expires_at` to 30 days from now. That's two extra statements that run only when the existing once-a-minute `last_used_at` update changed a row. Unbound tokens keep their fixed expiry.
*Why:* tokens are opaque and checked in the database on every request, so revocation is already immediate. Once a token can't be used without its key, short access tokens and refresh rotation protect nothing extra. The session expiry has to slide too, because `token_authenticate` rejects a token whose session has expired. Sliding only after the key matches means a copied token can't be kept alive without the key.

**ES256 (P-256) is the only accepted algorithm. It is not post-quantum.**
*Why:* it's the one algorithm that the Secure Enclave and Windows/Linux TPMs all support. ML-DSA would mean software-only keys on Windows and Linux, ~7 KB proof headers and a JOSE identifier that's still a draft. The trade-off and the migration path are tracked in [#1109](https://github.com/mattrax/Mattrax/issues/1109).

**Proof checks are stateless.** A proof must:
- have the request method as `htm`
- have an `htu` equal to `MATTRAX_PUBLIC_URL` plus the original request path, including `/api/v1` (query and fragment ignored). Both sides parse the URL and compare a normalised scheme, host, port and path, so case, default ports and trailing slashes don't matter.
- carry `ath` (the access-token hash) when it accompanies an access token. The proof on the admin-token `POST /tenants` only binds the owner grant and has no `ath`.
- have an `iat` within 60 seconds of server time
- be signed by the key in its `jwk` header

There are no server nonces and no `jti` cache. The auth layers pass the method and the original, unstripped path to the authenticate functions alongside the headers.

**Request dispatch** in `authenticate_tenant_scoped`:

| Request | Treated as |
|---|---|
| `Authorization: DPoP mttx_…` plus a proof | bound account token |
| `Authorization: Bearer mttx_…` | unbound account token only |
| any other `Bearer` | GitHub OIDC |
| no `Authorization`, only a `DPoP` proof without `ath` | CI key |

`authenticate_account_scoped` uses the first two rows. `authenticate_account_scoped` and `authenticate_admin` reject a bare proof.
*Why:* nothing needs to be shared between server instances and there are no extra round trips. Replaying a proof means capturing it from inside TLS and repeating that same request within 60 seconds.

**`MATTRAX_PUBLIC_URL` is required.** The server won't start without it, and the Host-header fallback in `ApiState::base_url` is removed. `tenant.server` in config must be this URL.
*Why:* `htu` needs one fixed origin to compare against. Behind a TLS-terminating proxy, the Host header gives the wrong scheme. MDM, mail links and GitHub OIDC already depend on the public URL.

**The key is bound when the token is issued, not at authorization.** There is no `dpop_jkt` parameter.
*Why:* PKCE already ties the loopback authorization code to the CLI that started the flow, and only the polling client knows the device code.

~~**Both login flows stay.**~~ **Superseded by `SERVER_SIMPLIFICATION_PLAN.md`:** the CLI signs in only by polling (the device flow). It opens the browser or prints the URL, and the code is confirmed on the approval page. The loopback flow is removed.

**Unchanged:** browser cookie sessions and the admin token itself. **Superseded:** third-party clients must also use DPoP (no bearer tokens or refresh tokens), and GitHub Actions OIDC becomes generic workload OIDC (`OIDC_PLAN.md`).

### CI keys

**Superseded: CI keys are dropped** (`SERVER_SIMPLIFICATION_PLAN.md`). Workload OIDC is the only workload mechanism, so the rest of this section isn't built.

**CI outside GitHub Actions authenticates with a key listed in the tenant's configuration:**

```yaml
tenant:
  ci:
    keys:
      - name: gitlab-deploy
        thumbprint: <base64url SHA-256 JWK thumbprint>
```

- `mttx ci-key` generates a P-256 key. It prints the PKCS#8 PEM private key for the CI secret store, and the thumbprint for the config.
- In CI, `MTTX_KEY` holds the PEM.
- Every request then carries only a `DPoP` proof signed by that key, with no access token and no `ath`.
- The server authenticates a tenant-scoped request when the proof is valid and its key thumbprint is listed in the tenant's active configuration.
- The caller gets the same CI role as GitHub OIDC (`github_role_allows`): everything except approving or promoting deployments and changing tenant settings.
- Deployment history records the key with a new `Actor::CiKey { name, thumbprint }` variant.

*Why:* this mirrors GitHub OIDC exactly. Trust lives in reviewed config and is checked per request against the active deployment, and nothing is issued or stored on the server. The config only needs the thumbprint, because every proof carries its public key. Removing the entry and deploying revokes the key.

### CLI keys

**One key per server login.** The key is created at `auth login` (and at `init` for the owner grant) and deleted at `auth logout`. Logout revokes the access token through `/oauth/revoke`. Saving a new login for a server (from `auth login` or `init`) first logs out any existing one, so no token or hardware key is orphaned.

**Hardware-backed where available, with a software fallback.** The first release supports macOS Secure Enclave, Windows TPM 2.0 and Linux TPM 2.0. When no hardware is available, the CLI uses a software key stored in `credentials.json` (mode 0600). `auth status` shows which protection a login has.

**Signing is silent, with no Touch ID or Windows Hello prompt.**
*Why:* the threat is credentials being copied off the machine, and a non-exportable key already stops that. Prompting would add an unlock lifecycle to every command and only matters against same-user malware, which is out of scope.

**Prefer an existing crate for platform crypto.** The candidate is [`hardware-enclave`](https://github.com/godaddy/hardware-enclave) (Secure Enclave through a CryptoKit bridge, Windows CNG, Linux tss-esapi, P-256). It's adopted only if a prototype shows it does all of the following:

- creates and uses a Secure Enclave key from an unsigned/ad-hoc-signed CLI without keychain entitlements
- creates and uses TPM keys on Windows and Linux
- signs a P-256 digest and exports the raw public key
- has acceptable signing latency for one signature per request

Otherwise we build the providers ourselves.

**Credential record.** For each server URL it stores the email, access token, expiry, key protection level and key reference. For software keys it also stores the private key.

**Credential order in the client:**
1. the admin token (`with_token`, used only by `init`)
2. `MTTX_KEY`
3. the stored bound login
4. GitHub Actions OIDC

A set but unparsable `MTTX_KEY` is an error, not a fallthrough. `MTTX_TOKEN` is removed from `crates/client/src/client.rs`, `apps/mttx/src/commands/validate.rs` and `apps/mttx/src/commands/init.rs`. `Client::with_token` is kept only for the admin token. `signin::finish_grant` calls `/me` through the DPoP path.

### Threat model

Protects against:
- theft of `credentials.json`, backups or disk snapshots
- tokens leaked through logs or a server-side token leak being replayed elsewhere

Does not protect against:
- malware running as the same user, or root, on an unlocked machine (it can ask the key to sign)
- software-key logins (status shows them)
- a leaked `MTTX_KEY`: until its thumbprint is removed from config and deployed, it can do anything the CI role allows, including device actions and writing secrets
- a user approving a malicious client

## Changes

1. **CLI target selection:**
   - add the global `--config` and route it to `load_metadata`, `load_path` and `mttx_config::resolve`
   - remove the positional paths from `validate` and `init`, `--server`/`--url` from `auth`, and the `--tenant` flags
   - remove the no-config `CLOUD_URL` fallbacks
   - have `init` write the exact `--config` path
2. **Server:**
   - verify DPoP proofs (with `htu` against the required `MATTRAX_PUBLIC_URL`), passing the method and full path into `authenticate_account_scoped`, `authenticate_tenant_scoped` and `authenticate_admin`
   - add `api_tokens.jkt`, and the thumbprint check before sliding in `token_authenticate`
   - issue bound tokens on the code exchange, the device exchange and `POST /tenants`, with no refresh token, `token_type: "DPoP"` and a 30-day `expires_in`
   - reject bound tokens sent as `Bearer`
   - add `tenant.ci.keys` to `crates/config-schema`, key authentication next to GitHub OIDC in `authenticate_tenant_scoped`, and `Actor::CiKey`
3. **CLI auth:**
   - add the key abstraction with a software provider, and attach proofs to token and API requests
   - rewrite the credential format
   - delete refresh handling (`ensure_session_fresh`, `LockGuard` and their tests)
   - revoke the access token on logout, and log out any existing credential before saving a new one
   - remove `MTTX_TOKEN`, and add `MTTX_KEY` and `mttx ci-key`
   - add a listening mode to the testkit `TestServerBuilder`: bind `127.0.0.1:0`, use `http://127.0.0.1:<port>` as the public URL, serve the router and expose the URL. CLI integration tests write that URL into a temporary config's `tenant.server`. Server-side proof tests keep using the in-process router with `http://mattrax.test`.
4. **Hardware providers:** prototype the crate, then add macOS, Windows and Linux providers, and report protection in `auth status`.
5. **Docs:**
   - update the **API token** concept in `AGENTS.md`: bound CLI tokens are session-long with no refresh token, and CI also authenticates with a key listed in `tenant.ci.keys`. This needs approval.
   - update `docs/guide.md` and `docs/self-hosting.md` for the auth changes and the required `MATTRAX_PUBLIC_URL`
   - add a new approved page, `docs/advanced.md`, covering environment config files with `--config` and CI keys for non-GitHub CI
