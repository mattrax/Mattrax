# 04. Tenants and deployments

Depends on: 02 (sessions, `TenantCreator`) and 03 (permissions, `tenant_grants`).

This part owns the tenant itself: creating a tenant without a link, delete and restore, the `tenants.domain` and `tenants.enrollment_token` columns, and the parts of `GET /tenants/:tenant` that don't involve Cloud Services. Part 06 adds linked creation, unlinking at purge, and the link and billing fields.

## Creating a tenant

`POST /api/v1/tenants {tenant_id, name, return_to?}` takes a client-generated `tenant_id` (a ULID) and is idempotent on `(tenant_id, requester)` in both modes: if the tenant exists and its genesis actor is the requester, it returns `Created`; if it exists under someone else, `409 tenant-id-taken`; otherwise it creates the tenant, or with Cloud Services returns a fresh `approve_url` (part 14). It requires `TenantCreator`: a person signed in through the server provider whose claims match `MATTRAX_LOGIN_CLAIM`. Bearer tokens can't create tenants, because `TenantCreator` needs a session.

The server mode decides; there's no `link` choice:

| Server mode | `POST /tenants` |
|---|---|
| `MATTRAX_SERVICES_URL=off` | Creates the tenant now, unlinked |
| Self-hosted with Cloud Services, and cloud mode | Returns `AwaitingApproval {tenant_id, approve_url, expires_at}`, where `expires_at` is the `state` expiry. The link callback creates the tenant, linked, then redirects to `return_to` (a same-origin path; default `/new?tenant=<id>`, so the web UI can show the genesis YAML) (part 06) |

When Cloud Services is on, every new tenant is linked. A tenant that is later unlinked, or whose link is revoked, links again with `mttx services link` or the **Link to Cloud Services** button.

### Genesis

Every tenant starts with deployment 1, rendered by the server and active immediately:

```yaml
tenant:
  name: <name>
  access:
    - role: administrator
      provider: server
      subject: <creator's subject>
    # added for linked creation when the server provider is Mattrax SSO:
    - role: administrator
      provider: server
      claims: { "https://mattrax.app/orgs": <org>/owner }
    - role: administrator
      provider: server
      claims: { "https://mattrax.app/orgs": <org>/admin }
```

- **The creator is granted by `subject`, not email.** A reassigned mailbox or re-registered account can't inherit the tenant.
- **Organisation members get nothing by default.** Only owners and admins are granted administrator. Tenants add `member` entries themselves if they want them.
- **It goes through the normal deployment path internally:** validate, compile, store, then activate. The actor is the creator.
- **Writing the repository.** `mttx init` and the web UI export deployment 1 as YAML (`GET /tenants/:tenant/deployments/1/config?format=yaml`) and write it out. Today export only writes resolved JSON to `mattrax.json` (`crates/client/src/deployment.rs:95-142`).
  - The YAML rendering of the resolved configuration skips defaults and nulls.
  - `tenant.id` and `tenant.server` are added on the client side, as today.
- **New tenant columns:**
  - `tenants.enrollment_token`: a random 128-bit, URL-safe value, `UNIQUE`, generated here. It is used and rotated in part 05.
  - `tenants.domain`: `UNIQUE`, nullable. It replaces the `tenant_domains` table.

### Removed

- **Registration modes:** `Registration` (`crates/api/src/lib.rs:141`), `MATTRAX_REGISTRATION`, and `AdminOrScope`/`AdminOrScopeLayer` together with its unauthenticated `__admin()` caller (`auth.rs:549-568`).
- **The admin token:** `MATTRAX_ADMIN_TOKEN`, `authenticate_admin`, `CreateTenantRequest.owner_email`, `owner_grant` and `issue_cli_grant`.
- **The per-creator limit of 5** (`sql_impl.rs:1138-1154`). On Cloud, Cloud Services enforces limits. On self-hosted servers, `MATTRAX_LOGIN_CLAIM` decides who can create tenants.
- **Accounts:**
  - the `tenant_accounts` and `deployment_accounts` tables;
  - `tenant_list_for`, `tenant_get_for` and `tenant_accounts_list`;
  - the account copy on activation (`sql_impl.rs:486-508`);
  - `accounts:` in config, with its `missing-accounts` validation.
- **Health fields:** `Health.registration`, `Health.login` and `LoginMode`. `GET /api/v1/health` now returns `{version, storage, depot, services: "off" | "self-hosted" | "cloud"}`.

## Reading, listing, deleting and restoring

| Route | Requirement | Behaviour |
|---|---|---|
| `GET /api/v1/tenants?deleted=` | `Session` | Lists tenants where the caller has any permission. Candidates come from `tenant_grants` and are then evaluated. Each result has its name and the caller's permissions. With `?deleted=true`, soft-deleted tenants are evaluated under their last active configuration. |
| `GET /api/v1/tenants/:tenant` | `TenantAdmin` | Returns the tenant, the caller's identity and permissions, warnings, and the enrollment URL (with `devices:manage`). Part 06 adds link status and billing, which absorbs `GET /tenants/:tenant/services`. |
| `DELETE /api/v1/tenants/:tenant` | `tenants:write` | Soft-deletes the tenant. A link is kept until purge (part 06), so restoring brings it back. |
| `POST /api/v1/tenants/:tenant/restore` | `TenantPermission<tenants:write>` (include-deleted), evaluated against the last active configuration | Restores the tenant. `tenant_grants` rows are kept until purge. |

Tenant purge (`tenant_purge_finish`, `sql_impl.rs:1364-1393`) is updated for every table this refactor adds, removes or merges.

## Deployments

Approving a deployment activates it. Rolling back means approving an earlier deployment.

```sql
CREATE TABLE deployment_activations (
  tenant_id    TEXT NOT NULL REFERENCES tenants(id),
  seq          INTEGER NOT NULL,
  version      INTEGER NOT NULL,
  actor        TEXT NOT NULL,      -- Actor JSON
  activated_at TEXT NOT NULL,
  PRIMARY KEY (tenant_id, seq),
  FOREIGN KEY (tenant_id, version) REFERENCES deployments (tenant_id, version)
);
```

**Schema.** `deployments.status`, `approved_by` and `approved_at` are dropped. A deployment that has never been activated is pending. `tenants.active_version` stays as the pointer. The API shows each deployment's activations and its state: `pending`, `active` or `superseded`.

**`POST /tenants/:tenant/deployments/:version/approve`** (`deployments:approve`). In order:

1. Accept any deployment that isn't active.
2. Compute the warnings.
   - The stale-base warning applies only to deployments never activated whose `base_version` isn't the active version, so a rollback never needs `force` for staleness.
   - Other risky-change warnings are unchanged. There are no access-change warnings.
3. Run the lockout check. If the new configuration would not accept the caller, or would not give them `deployments:approve`, the approval is refused with `approver-locked-out`. `force` can't override this.
   - "Accept" covers the provider identity and `max_session_age` (part 02). This catches removing the approver's provider, or rotating an inline SAML certificate.
   - The check evaluates the caller (its current claims, from a session or a bearer token) against the new configuration's compiled access.
   - Together with `server-admin-required` (part 03), it's the only lockout protection, so it can't be forced. With no break-glass, refusing an approval is better than leaving a tenant nobody can approve for.
   - `ensure_actor_kept` (`handlers_deployments.rs:688-744`) becomes this check, for every caller.
4. When `tenant.domain` is set and differs from the current one, check that `_mattrax.<domain>` has a TXT record containing the tenant ID. Otherwise refuse with `domain-unverified`. This happens before the transaction, and stops one tenant claiming another's domain for Android work-email discovery (part 05).
5. In one depot transaction:
   - append the activation row;
   - move `active_version`;
   - replace `tenant_grants` (part 03);
   - set `tenants.domain`.

   A unique violation on the domain rolls everything back with `domain-taken`.

Today `sync_discovery` runs after the approval has committed (`handlers_deployments.rs:646-653`), so a failed sync reports an error for a deployment that is already active. It's deleted, along with `sync_tenant_domain` and `tenant_domain_set`.

**Removed:**

- **Promote:** `POST /deployments/:version/promote`, `deployment_promote`, `deployments:promote`, `mttx deployment promote`, `Client::promote_deployment`, and the promote tests (`tests/deployments.rs:38`, `github_actions.rs:152`).
- **SSO domain discovery:** `tenant_sso_domains`, `sync_sso_domains` and the `0002` migration.

## Tests

- **Rewrite:**
  - `tenants.rs`: the registration tests become creation-by-session tests;
  - `admin_deployments.rs` and `deployments.rs`: the activation log, rollback and lockout;
  - `system.rs`.
- **Delete:** `activating_a_deployment_replaces_tenant_accounts` and the depot test `test_tenant_email_limit`.
- **New:**
  - genesis equals the exported YAML;
  - subject-based genesis grant;
  - TXT verification and `domain-taken`;
  - the activation is atomic;
  - listing through the index;
  - restore under the last configuration;
  - lockout when the approver's provider is removed.