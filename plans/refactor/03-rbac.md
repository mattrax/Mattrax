# 03. RBAC: roles, permissions, access, bearer tokens

Depends on: 01. Runs in parallel with 02 through the `Caller` contract below.

## Contract: `Caller` → permissions

A caller is an identity from a SAML or OIDC provider. There's no person or workload kind: the only difference is how the credential arrives, and that lives in `session`.

```rust
pub struct Caller {
    provider: IdentityKey,         // oidc:{iss}#{aud} or saml:… (part 02)
    via_server: bool,              // provider == current server provider identity
    subject: String,
    email: Option<String>,         // verified only
    claims: Claims,
    session: Option<SessionRef>,   // cookie or DPoP; None for a bearer token
}
pub struct SessionRef { id: SessionId, origin: String, claims_checked_at: Timestamp }

pub fn accepts(caller: &Caller, config: &CompiledAccess) -> bool;          // identity-key match; max_session_age when session is Some.
// Keys carry the provider kind (part 02), so sessions only match sign-in providers and bearer callers only token providers.
pub fn permissions(caller: &Caller, config: &CompiledAccess) -> PermissionSet;
// CompiledAccess holds the tenant's provider table, Vec<{id, identity_key, max_session_age}>, with entries compiled to identity keys,
// plus the server provider's identity key and MATTRAX_SSO_MAX_SESSION_AGE. Part 02 owns
// IdentityKey::for_provider(&ProviderConfig); this part fills the table with it.
```

- Part 02 builds a `Caller` from a cookie or DPoP session (`session: Some`).
- This part builds one from a bearer token (`session: None`, see "Bearer tokens"), and implements `accepts` and `permissions`.
- `CompiledAccess` lives in the configuration cache (part 01 §4).

## Permissions

| Permission | Covers |
|---|---|
| `deployments:read` | List and get deployments, export configuration, download files. |
| `deployments:write` | Create deployments, upload files. |
| `deployments:approve` | Approve, which activates the deployment. Approving an earlier deployment is a rollback. |
| `secrets:read` | List secret names and versions. |
| `secrets:write` | Put and delete secrets. |
| `devices:read` | List and get devices and device actions. |
| `devices:manage` | Device actions, deleting devices, enrolling shared devices, rotating the enrollment token. |
| `devices:self-enroll` | Enroll a device as its user. |
| `apns:read` | Read the APNs certificate state. |
| `apns:write` | Create and import APNs requests. |
| `tenants:write` | Delete and restore the tenant; link and unlink Cloud Services. |

**Route requirements.** Each route in `crates/api` declares one requirement:

| Requirement | Meaning |
|---|---|
| `Public` | No caller needed. |
| `Session` | Any caller with a session (cookie or DPoP). Bearer tokens only work on tenant routes. |
| `TenantCreator` | A session that came through the server provider and matches `MATTRAX_LOGIN_CLAIM`. |
| `TenantAdmin` | Any permission in the tenant except `devices:self-enroll` alone. This is the Administrator definition. |
| `TenantPermission<P>` | Permission `P` in the `:tenant` path tenant. An include-deleted variant is used by restore. |

Enrollment and approval routes get their tenant from the token or the approval, not from the path. They check `devices:self-enroll` or `devices:manage` in the handler. `validate_access_control` (`serve.rs:467`) checks that every route declares a requirement.

**One permission catalogue, in `crates/domain`.** Today permissions exist only in `crates/api` (`define_scopes!`, `access.rs:28-70`), and `config-schema` can't see them.

- `mttx_domain::permissions` holds the `Permission` enum (name and description for each permission above) and the built-in roles (`administrator` = every permission, `self-enrollment` = `devices:self-enroll`).
- `config-schema` depends on `mttx-domain` and validates against it, so `mttx validate` (through `mttx-config`) and the server's deployment create check the same list.
- `crates/api` generates its `TenantPermission<P>` marker types from the same enum, with `define_permissions!` replacing `define_scopes!`. The OpenAPI document lists them from there too.

**Code changes** (`crates/api/src/access.rs:51-67`):

- `define_scopes!` becomes `define_permissions!` over `mttx_domain::Permission`.
- `TenantScopeLayer` becomes the `TenantPermission` layer.
- Removed:
  - the scopes `account:read`, `tenants:read`, `deployments:promote`, `enrollments:create` and `offline_access`;
  - `OAUTH_FLOW_SCOPES`, `normalize_granted_scopes` and `all_scope_names()`;
  - the CI scope lists in `config-schema` (`CI_DEFAULT_SCOPES`, `CI_GRANTABLE_SCOPES`, `CI_FORBIDDEN_SCOPES`, `ci-forbidden-scope`).

## Roles and access in configuration

```yaml
tenant:
  roles:                                    # custom; administrator and self-enrollment are built in
    helpdesk: [devices:read, devices:manage]
    viewer: [deployments:read, devices:read, secrets:read, apns:read]
    ci: [deployments:write, secrets:read]
  providers:                                # part 02; token providers have no client_id
    - id: github
      oidc: { issuer: https://token.actions.githubusercontent.com }
    - id: aws
      oidc: { issuer: https://<id>.tokens.sts.global.api.aws }
  access:
    - role: administrator
      provider: server                      # Mattrax SSO on Cloud
      claims: { "https://mattrax.app/orgs": org_123/admin }
    - role: administrator
      provider: entra                       # Entra SAML sends groups under the full claim URI
      claims: { "http://schemas.microsoft.com/ws/2008/06/identity/claims/groups": 6f1c…-it-admins }
    - role: helpdesk
      provider: entra
      email: alice@acme.com
    - role: self-enrollment
      provider: entra
    - role: ci
      provider: github
      subject: repo:acme/fleet:ref:refs/heads/main
      claims: { repository_id: "123456789" }
    - role: ci
      provider: aws
      subject: arn:aws:iam::123456789012:role/deploy
```

**Who an entry applies to.** Each entry names one `provider`: a tenant provider's `id`, or `server`.

**Narrowing**

- `claims`: every listed claim must match.
  - Strings must be equal. Arrays must contain the value. Numbers compare as decimal strings.
  - Nested objects match key by key (AWS namespaces its claims).
  - SAML attributes count as multi-valued claims.
- `email` and `email_domain`: compared with the session's verified email, ignoring case.
- `subject`: the provider's subject (`sub` or NameID). Genesis uses it (part 04).

**Required narrowing** (validation errors)

- **Entries on a token provider** (an OIDC provider without `client_id`) must set `subject`, the exact `sub`. Claims alone, such as `ref: refs/heads/main`, would match tokens from every repository or account the issuer serves.
  - GitHub's `sub` names the repository and ref, and can be customised to include `repository_id`.
  - AWS's `sub` is the role.
- **`provider: server` entries** must always narrow with `subject`, `email`, `email_domain` or a claim. On Mattrax SSO, that claim must be `https://mattrax.app/orgs`, because Mattrax SSO signs in any Mattrax account and a claim like `email_verified: true` would match everyone.
  - The server provider can change after a deployment is validated (an operator can drop `MATTRAX_SSO_*` and fall back to Mattrax SSO). So the rule is also applied when access is compiled: an entry that breaks it for the current server provider matches nobody.

**Roles:** an entry grants `role` or `roles: [...]`. A caller's permissions are the union over every entry that matches.

**No limits on what a role may grant**, including to token providers. The tenant's administrators decide, and there are no access-change warnings. The documented example role `ci` is `[deployments:write, secrets:read]`, because `mttx deployment create` lists secrets (`crates/client/src/deployment.rs:22`). It isn't built in.

**Validation** is `Config::validate(server_provider: ServerProviderKind)` in `config-schema`, where the kind is `MattraxSso`, `Other` or `Unknown`. It runs in `mttx validate`, in `mttx deployment create` before upload, and again on the server at deployment create. Each issue has a JSON pointer. Offline, `mttx validate` passes `Unknown`, which applies every rule except the Mattrax SSO claim restriction. The server passes the real kind, and compiling access applies it again (see "Required narrowing"):

- role names are unique and don't shadow built-ins;
- every permission a role lists exists in the catalogue (`unknown-permission`, at `/tenant/roles/<role>/<i>`);
- every `role` or `roles` an access entry grants is built in or defined in `tenant.roles` (`unknown-role`, at `/tenant/access/<i>/role`);
- a custom role that no entry grants is a warning (`unused-role`);
- at least one `administrator` entry uses `provider: server` with valid narrowing (`server-admin-required`). An outage of a tenant IdP can then never lock the tenant out. It's an ordinary access entry, not a break-glass, and genesis already writes one (part 04);
- `provider` names a declared provider or `server`;
- a tenant provider can't have the server provider's identity (part 02);
- a token provider's `(issuer, audience)` can't equal any sign-in provider's `(issuer, client_id)`, including the server provider's (`token-provider-overlaps-sign-in`). Otherwise ID tokens issued to this server, such as Mattrax SSO's with `aud` = `MATTRAX_PUBLIC_URL`, would be accepted as unbound bearer tokens. Compiling access applies this again against the current server provider.

**Matching** is implemented once, in `crates/api-backend/src/access.rs`, for every caller.

## Administrators and users

| Permissions in a tenant | The caller is | They can |
|---|---|---|
| Any permission besides `devices:self-enroll` | Administrator | See and act in the tenant (web UI and CLI), within those permissions |
| Only `devices:self-enroll` | User | Enroll their own devices |
| None | n/a | Not see the tenant. Requests get `403 no-access` |

Signing in to the server needs no tenant permission. `/login` is gated only by `MATTRAX_LOGIN_CLAIM` (part 02).

## Bearer tokens

CI presents an OIDC token from a **token provider**: a tenant provider with `oidc: {issuer, audience?}` and no `client_id` (part 02). `audience` defaults to `MATTRAX_PUBLIC_URL`. Token providers can't be used to sign in, and aren't listed on `/login/:tenant`. Bearer tokens are accepted only from token providers, never from sign-in providers, so an ID token can't be replayed as an unbound credential.

For a tenant route with `Authorization: Bearer <JWT>`:

1. Decode the token without verifying it, and read `iss`.
2. Find the tenant's token providers with that issuer. If there are none, return `401` without fetching anything.
3. Verify the token with `jsonwebtoken` against the per-issuer JWKS cache (part 02, "Protocol libraries") and the provider's audience. Read `header.alg` first: it must be RS256, ES256 or ES384, and the JWK chosen by `kid` must belong to that algorithm's family. Then verify with `Validation::new(header.alg)`. `jsonwebtoken` 12 refuses a `Validation` that mixes families (`decoding.rs:361-365`). If verification fails, return `401`.
4. Build the `Caller` (`session: None`) and evaluate it like any other. With no matching entry, return `403 not-allowed`. If the endpoint's permission is missing, return `403 insufficient-permission`.

A token is checked on every request and lasts until its `exp`, so `max_session_age` doesn't apply.

**Supported issuers:**

- GitHub Actions (`https://token.actions.githubusercontent.com`);
- AWS IAM outbound identity federation: a per-account issuer from `sts:GetWebIdentityToken`, enabled once per account with `aws iam enable-outbound-web-identity-federation`;
- any other OIDC issuer.

The server has no GitHub- or AWS-specific code. `mttx` reads the GitHub token itself. AWS and other CI systems pass a token in `MTTX_OIDC_TOKEN` (part 08).

**Removed:**

- `tenant.ci.github`, and the access-entry keys `issuer` and `audience`;
- `github_allowed`, `github_grants` and `github_can_create_deployments` (`oidc.rs:232-247`);
- the `github-access-removed`, `accounts-removed` and `ci-changed` checks and warnings (`handlers_deployments.rs:207-331`).

## Actors

The `Actor` JSON stored in `deployments.created_by` and `deployment_activations.actor` (part 04) is one shape, `{provider, subject, email?}`, where `provider` is the identity key. It replaces both `Account` and `Github`.

There's no operator actor, because there's no break-glass.

## Tenant index: `tenant_grants`

`GET /tenants` mustn't evaluate every tenant's rules, because on Mattrax Cloud that means every tenant. So activating a deployment writes its access entries to an index:

```sql
CREATE TABLE tenant_grants (
  tenant_id   TEXT NOT NULL REFERENCES tenants(id),
  lookup_hash BLOB NOT NULL,   -- sha256(provider | kind | name | value)
  PRIMARY KEY (tenant_id, lookup_hash)
);
CREATE INDEX tenant_grants_lookup ON tenant_grants (lookup_hash);
```

**What goes in**

- `provider` is the tenant provider's identity key, or the literal `server`.
- Each entry contributes one row, from its most selective condition. In order: `subject`, a top-level claim (`kind = claim`, `name` = claim name), `email`, `email_domain`, then `any`. Nested-object claims aren't indexed; an entry with only those falls through to the next condition.
- **One canonical encoding on both sides:** `email` and `email_domain` lowercased, strings as they are, numbers as decimal strings.

**Lookup**

1. The caller hashes its candidate tuples:
   - `any`;
   - `subject`, `email` and `email_domain`;
   - each `(claim, value)` pair from its claims, with arrays flattened.
2. It does this for its own identity key, and also for `server` when `via_server` is true.
3. The matching tenants are only candidates. Each is evaluated in full against its cached configuration.

**Maintenance**

- Rows are replaced in the activation transaction (part 04) and removed at purge.
- Because `server` is stored literally, changing the server provider needs no rewrite.
- Hashing keeps MySQL keys within InnoDB's limit, even with long SAML URLs and claim names.

## Tests

- **Rewrite:** `api_access.rs`, `access.rs`, and `github_actions.rs` (as token-provider tests on the testkit issuer).
- **New:**
  - an AWS-style nested claim;
  - an ES384 token;
  - the narrowing errors (`provider: server`, and token-provider entries without `subject`);
  - `unknown-role` and `unknown-permission` from `mttx validate`, without a server;
  - `server-admin-required` when the last server-provider administrator entry is removed;
  - a bearer ID token from a sign-in provider refused, including a token provider on the Mattrax SSO issuer with the default audience;
  - an RS256 (GitHub) token and an ES256 token both verifying through the same path;
  - an entry that becomes too wide after the server provider changes matching nobody;
  - a lookup returning exactly the matching tenants;
  - `subject` narrowing.