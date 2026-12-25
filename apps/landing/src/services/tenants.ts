import { Effect } from "effect";
import { Forbidden } from "./api";
import { isHosted, tenantLimit } from "./billing";
import { invalidRequest, normaliseCode, notFound, nowSeconds } from "./common";
import type { MattraxAccount } from "./matching";
import { ServicesConfig } from "./platform";
import type { ServerRow, TenantPermissions } from "./tenant-store";
import { TenantStore } from "./tenant-store";
import { parseTenantId } from "./tokens";
import { isKeyId } from "./signing";

export const TENANTS_WRITE = "tenants:write";

export interface TenantView {
  readonly server_key: string;
  readonly tenant_id: string;
  readonly name: string;
  readonly deleted: boolean;
  readonly origin: string | null;
  readonly connected: boolean;
  readonly hosted: boolean;
  readonly permissions: readonly string[];
  readonly subscription_status: string | null;
}

export interface TenantDetail extends TenantView {
  readonly version: string | null;
  readonly last_seen_at: number;
  readonly enrollment_limit: number | null;
}

const view = (entry: TenantPermissions) =>
  Effect.gen(function* () {
    const store = yield* TenantStore;
    const tenant = yield* store.tenant(entry.server_key, entry.tenant_id);
    const server = yield* store.server(entry.server_key);
    if (!tenant || !server) return null;
    const result: TenantView = {
      server_key: entry.server_key,
      tenant_id: entry.tenant_id,
      name: tenant.name,
      deleted: tenant.deleted === 1,
      origin: server.origin,
      connected: server.connected === 1,
      hosted: yield* isHosted(entry.server_key),
      permissions: entry.permissions,
      subscription_status: tenant.subscription_status,
    };
    return { tenant: result, server };
  });

export const myTenants = (account: MattraxAccount) =>
  Effect.gen(function* () {
    const store = yield* TenantStore;
    const tenants: TenantView[] = [];
    for (const entry of yield* store.accessFor(account)) {
      const found = yield* view(entry);
      if (found) tenants.push(found.tenant);
    }
    return tenants.sort((a, b) => a.name.localeCompare(b.name) || a.server_key.localeCompare(b.server_key) || a.tenant_id.localeCompare(b.tenant_id));
  });

export const tenantDetail = (account: MattraxAccount, keyId: string, tenant: string) =>
  Effect.gen(function* () {
    const tenantId = parseTenantId(tenant);
    if (!isKeyId(keyId) || !tenantId) return yield* notFound();
    const store = yield* TenantStore;
    const permissions = yield* store.permissionsOn(account, keyId, tenantId);
    if (permissions.length === 0) return yield* notFound();
    const found = yield* view({ server_key: keyId, tenant_id: tenantId, permissions });
    if (!found) return yield* notFound();
    const detail: TenantDetail = {
      ...found.tenant,
      version: found.server.version,
      last_seen_at: found.server.last_seen_at,
      enrollment_limit: yield* tenantLimit(keyId, tenantId),
    };
    return detail;
  });

const CLAIM_CODE = /^[A-Z0-9]{8}$/;

export const formatClaimCode = (code: string) => `${code.slice(0, 4)}-${code.slice(4)}`;

export const claimServer = (account: MattraxAccount, input: { readonly code: string }) =>
  Effect.gen(function* () {
    if (!account.emailVerified) {
      return yield* new Forbidden({ code: "email_unverified", message: "Verify your email address before claiming a server." });
    }
    const code = normaliseCode(input.code);
    if (!CLAIM_CODE.test(code)) return yield* invalidRequest("A claim code is eight letters and digits, like ABCD-EFGH.");
    const store = yield* TenantStore;
    const claimed = yield* store.claim(formatClaimCode(code), account.id, yield* nowSeconds);
    if (!claimed) {
      return yield* new Forbidden({
        code: "claim_invalid",
        message: "That claim code is wrong, expired or already used. Restart the server or wait for its next connection to log a new claim link.",
      });
    }
    return { server_key: claimed.key_id, origin: claimed.origin };
  });

export interface GrantServer {
  readonly keyId: string;
  readonly hosted: boolean;
  readonly owner: string | null;
  readonly writable: boolean;
}

export function mayCreateTenant(servers: readonly GrantServer[], accountId: string): boolean {
  if (servers.some((server) => server.hosted)) return true;
  return servers.length > 0 && servers.every((server) => server.owner === accountId || server.writable);
}

export const grantServers = (account: MattraxAccount, servers: readonly ServerRow[]) =>
  Effect.gen(function* () {
    const store = yield* TenantStore;
    const access = yield* store.accessFor(account);
    const result: GrantServer[] = [];
    for (const server of servers) {
      const live = new Set((yield* store.tenantsOf(server.key_id)).filter((tenant) => tenant.deleted === 0).map((tenant) => tenant.tenant_id));
      result.push({
        keyId: server.key_id,
        hosted: yield* isHosted(server.key_id),
        owner: server.owner_user_id,
        writable: access.some((entry) => entry.server_key === server.key_id && live.has(entry.tenant_id) && entry.permissions.includes(TENANTS_WRITE)),
      });
    }
    return result;
  });

export const claimUrl = (code: string) => Effect.map(ServicesConfig, (config) => `${config.publicUrl}/services/claim?code=${code}`);
