# 08. CLI (`mttx`)

- **08a** (configuration selection, one config reader, DPoP keys) depends on nothing and can start now.
- **08b** (sign-in, tenants, init, services, CI tokens) depends on 02 and 04.
- **08c** (hardware keys) depends on 08a.

## 08a. Configuration and keys

### Choosing the target

- **Configuration is the only source of the target** for every command that acts on a tenant.
  - `tenant.server` and `tenant.id` come from the selected file.
  - A missing `tenant.server` means Mattrax Cloud, `https://manage.mattrax.app`.
- **A global `--config <path>` selects the file.** Without it, `mattrax.yaml` is discovered from the current directory, as today. The positional paths on `validate` and `init` are removed.
- **`--server` exists only on commands that don't act on a tenant:** `init`, `auth login|logout|status` and `tenants list`. With no config and no `--server`, they use Mattrax Cloud.
- **Removed:**
  - the `--tenant` flags (`services`, `tenant delete`, `deployment export`);
  - `--url`;
  - the `CLOUD_URL` fallback in `deployment export` (`deployment.rs:378-381`).
- **Environments are config files.**
  - A base file holds policies, software and groups.
  - Each environment file `extends` it and holds the whole `tenant:` block: `id`, `server`, `name`, `domain`, `providers`, `roles` and `access`.
  - `resolve` refuses a key defined in two files (`extends-conflict`, `resolve.rs:826-846`), so tenant keys must live only in the environment file.
  - `mttx init --config staging.yaml` writes only the genesis tenant block. You add `extends: base.yaml` yourself.

### One config reader

- Delete the separate metadata parser in `crates/client/src/config.rs` (`read_metadata`, `CONFIG_NAMES` discovery and `Metadata::server_url`) and its `tests/config.rs`.
- Every command reads through `mttx_config::resolve`, or a tenant-only path built on it. That gives one meaning of `extends` and one place `--config` is routed.

### DPoP keys

- A key abstraction with a software provider: a P-256 key stored in `credentials.json`, mode `0600`.
- Proofs are attached to `/oauth/token` and API requests, with the `htu` rules from `02-identity.md`.

## 08b. Sign-in, tenants and commands

### Credentials

- `credentials.json` holds one record per server URL: `{email, provider_name, token, key: {protection: software|secure-enclave|tpm, reference | private_key}}`.
- Saving a new sign-in for a server signs out the old one first, revoking it with `DELETE /auth/session` and deleting its key.

**`mttx` talks only to the Mattrax server.** It holds no mattrax.app credential. Organisations, members and billing are managed on mattrax.app in the browser. Linking goes through the server (`mttx services link`), which opens the approval page.

**Where a request's credential comes from, in order:**

1. `MTTX_OIDC_TOKEN`: an OIDC token from any issuer.
2. GitHub Actions, detected automatically when `ACTIONS_ID_TOKEN_REQUEST_URL` and `ACTIONS_ID_TOKEN_REQUEST_TOKEN` are set (the workflow needs `permissions: id-token: write`). Requests a token with `audience` = the server URL, which is the token provider's default audience (part 03). Requested fresh for each command, so expiry never matters.
3. The stored sign-in for the server.

AWS and other CI systems pass a token in `MTTX_OIDC_TOKEN`. For AWS, the documented command is `MTTX_OIDC_TOKEN=$(aws sts get-web-identity-token --audience <server> --signing-algorithm ES384 --query WebIdentityToken --output text)`. Bundling an AWS SDK into `mttx` isn't worth it.

A CI token is sent as `Authorization: Bearer`. A stored sign-in is sent as `Authorization: DPoP` with a proof.

**Removed:**

- `MTTX_TOKEN` (`client.rs:107,284`, `validate.rs:68`, `init.rs:146`) and `Client::with_token`;
- the refresh handling: `ensure_session_fresh` (`client.rs:169-247`), the 401 retry, and `LockGuard` with its tests (`credentials.rs:117-224`);
- the loopback sign-in (`signin.rs:65-137`) and `auth login --device`;
- `all_scope_names()`;
- the calls to `/me` and to `GET /tenants` from `auth`.

### Commands

| Command | Behaviour |
|---|---|
| `mttx auth login` | Device flow. With a config, the approval carries its tenant, and offers the same options as `/login/:tenant`: the tenant's providers, plus the server provider when the tenant uses it. Without a config, the approval offers the server provider. Prints the code and opens the browser when it can. On `401 session-expired` from any command, `mttx` reruns this by itself. |
| `mttx auth logout` | `DELETE /auth/session` with a proof, then deletes the key and the record. |
| `mttx auth status` | `GET /auth/session`, plus, with a config, the caller's permissions in that tenant from `GET /tenants/:tenant`. Shows the key protection. |
| `mttx tenants list [--deleted]` | `GET /tenants`. |
| `mttx init [--config path] [--server url] [--name]` | See below. |
| `mttx tenant show [--rotate-enrollment-url]` | `GET /tenants/:tenant`: link status, billing, warnings, the enrollment URL and the web URL (`{server}/t/{tenant}`). Replaces `services status`. `--rotate-enrollment-url` rotates the enrollment token. |
| `mttx tenant delete` / `restore` | The config's tenant. |
| `mttx services link` | Starts the link flow, opens `approve_url`, then polls `GET /tenants/:tenant` until the link is active. If a link is already active, it reports that and exits successfully, so running it again after an interruption is safe. `--code` and `--no-open` are removed. |
| `mttx services unlink` | `DELETE /tenants/:tenant/services`. Refused on Mattrax Cloud. |
| `mttx deployment approve <version>` | Approves and activates. An earlier version means a rollback. `deployment promote` is removed. |
| `mttx apple apns setup` | One synchronous call that writes the plist. The outbox polling and `--no-open` are removed. |
| `mttx validate` | Adds the `androidenrollment.<domain>` CNAME and `_mattrax.<domain>` TXT hints when `tenant.domain` is set. Adds GitHub- and AWS-aware hints for entries on token providers, such as pinning `repository_id` or the role ARN. Reports the access errors from part 03 (`unknown-role`, `unknown-permission`, narrowing, `server-admin-required`) offline, from the shared catalogue in `mttx-domain`. The Mattrax SSO claim restriction depends on the server provider, so only the server checks it. |

**Removed commands:** `mttx enrollment create|show`, `mttx services retry`, `mttx services status` and `mttx deployment promote`.

### `mttx init`

1. Refuses if the `--config` path (default `./mattrax.yaml`) already exists.
2. Reads `GET /api/v1/health` for the Cloud Services mode.
3. Signs in without a tenant (server sign-in), or reuses the stored sign-in, and checks `can_create_tenants`.
4. Asks for the name.
5. Generates `tenant_id` and writes `<config>.pending` (server, name, `tenant_id`, requester subject), then calls `POST /tenants {tenant_id, name}`, which is idempotent on `(tenant_id, requester)`. When Cloud Services is on, the response is `AwaitingApproval { tenant_id, approve_url, expires_at }`. It records those in the pending file, opens `approve_url`, and polls `GET /tenants/:tenant` until the tenant exists. When `expires_at` passes, it calls `POST /tenants` again with the same ID, which returns `Created` or a fresh `approve_url`. Only `--abandon` deletes the pending file. Running `mttx init` again with a pending file resumes instead of creating another tenant. `--abandon` deletes the pending file (part 14).
6. Exports deployment 1's configuration and writes it, plus `tenant.id` and `tenant.server` (omitted on Cloud), to the config path atomically (temporary file, then rename), together with `AGENTS.md` from `apps/mttx/templates/AGENTS.md` (updated in part 00). Only then does it delete the pending file. If the config already exists with the pending file's `tenant.id`, step 1 treats `init` as done and deletes the pending file.

`mttx init` no longer branches on `Health.registration`, and no longer writes `accounts:` (`init.rs:95-209`).

### `crates/client` methods removed

- `get_tenant_service_outbox`, `retry_tenant_services` and `start_tenant_cloud_checkout`/`portal`;
- `create_enrollment`, `oauth_exchange_code`, `oauth_revoke` and `get_me`;
- `promote_deployment`, `reload_credentials` and `explicit_token`.

`with_client` and `with_tenant(Option<TenantId>)` (`commands.rs:148-172`) become one `with_tenant()`.

### Flows as machines

`SignIn`, `Init` and `Link` (the commands that wait or persist progress) are machines in `mttx-client` whose events are the typed responses and per-endpoint error enums of `mttx-api`'s existing `ruse` endpoint constants, called through a typed client, and the `mttx` binary is their shell (part 14). Other commands are plain sequences of typed calls. The string match on `unacknowledged-warnings` (`deployment.rs:296`) becomes a match on `ApproveDeploymentError::UnacknowledgedWarnings`.

## 08c. Hardware keys

Use hardware-backed keys where the machine has them:

- macOS Secure Enclave;
- Windows TPM 2.0;
- Linux TPM 2.0.

Elsewhere, fall back to the software key.

**Signing is silent.** The threat is credentials copied off the machine, and a key that can't be exported already stops that. A Touch ID or Windows Hello prompt would only help against malware running as the same user, which is out of scope.

**Crate choice.** Prototype [`hardware-enclave`](https://github.com/godaddy/hardware-enclave) first. Adopt it only if it does all of the following:

- creates and uses Secure Enclave keys from an ad-hoc-signed CLI without keychain entitlements;
- creates and uses TPM keys on Windows and Linux;
- signs P-256 digests and exports the raw public key;
- signs quickly enough for one signature per request.

Otherwise, build the providers ourselves.

**Threat model**

- **Protects against:** theft of `credentials.json`, backups or disk snapshots; tokens leaked through logs or from the server being replayed elsewhere.
- **Doesn't protect against:**
  - malware running as the user, or root, on an unlocked machine;
  - logins that use a software key, which `auth status` shows;
  - leaked CI tokens, which are short-lived and limited to the roles of their access entries.

## Tests

`apps/mttx` has no integration tests today. Add them on the testkit listening mode (part 01 §7):

- the device flow with DPoP;
- `init` with and without a link;
- `--config` selection and `extends`;
- the order of credential sources;
- re-signing in on `session-expired`.