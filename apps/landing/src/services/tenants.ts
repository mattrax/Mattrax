import { Effect } from "effect";
import { isHosted } from "./billing";
import { DAY, MINUTE, nowSeconds } from "./common";
import { Connections } from "./connections";
import type { AccessAccount } from "./protocol";
import type { ServerRow } from "./tenant-store";
import { TenantStore } from "./tenant-store";
import type { Account } from "./tokens";

export const CONNECTED_WITHIN_SECONDS = 2 * MINUTE;
export const ACCESS_TIMEOUT_MS = 3000;
export const ROUTE_MAX_AGE_SECONDS = 90 * DAY;

export const isConnected = (server: ServerRow, now: number) => server.last_seen_at >= now - CONNECTED_WITHIN_SECONDS;

export const accessAccount = (account: Account): AccessAccount => ({
  sub: account.id,
  email: account.email,
  email_verified: account.emailVerified,
  name: account.name,
});

export const askAccess = (keyId: string, account: Account) =>
  Effect.gen(function* () {
    const connections = yield* Connections;
    return yield* connections.request(keyId, { type: "access", body: { account: accessAccount(account) } }, ACCESS_TIMEOUT_MS);
  });

export interface TenantView {
  readonly tenant_id: string;
  readonly name: string;
  readonly permissions: readonly string[];
  readonly subscription: string | null;
}

export interface ServerView {
  readonly server_key: string;
  readonly origin: string;
  readonly connected: boolean;
  readonly hosted: boolean;
  readonly tenants: readonly TenantView[];
}

const serverView = (account: Account, keyId: string, origin: string, now: number) =>
  Effect.gen(function* () {
    const store = yield* TenantStore;
    const hosted = yield* isHosted(keyId);
    const server = yield* store.server(keyId);
    const offline: ServerView = { server_key: keyId, origin, connected: false, hosted, tenants: [] };
    if (!server || !isConnected(server, now)) return offline;
    const answer = yield* askAccess(keyId, account).pipe(
      Effect.catchTag("ServerRequestFailed", (error) => Effect.logInfo("A server did not answer access", { keyId, error: error.error }).pipe(Effect.as(null))),
    );
    if (answer === null) return offline;
    if (answer.tenants.length === 0) {
      yield* store.forgetSignIn(account.id, keyId);
      return null;
    }
    const billing = hosted ? new Map((yield* store.billingOf(keyId)).map((row) => [row.tenant_id, row.subscription_status])) : new Map<string, string | null>();
    const tenants = answer.tenants
      .map((tenant): TenantView => ({ tenant_id: tenant.tenant_id, name: tenant.name, permissions: tenant.permissions, subscription: billing.get(tenant.tenant_id) ?? null }))
      .sort((a, b) => a.name.localeCompare(b.name) || a.tenant_id.localeCompare(b.tenant_id));
    return { server_key: keyId, origin, connected: true, hosted, tenants } satisfies ServerView;
  });

export const myTenants = (account: Account) =>
  Effect.gen(function* () {
    const store = yield* TenantStore;
    const now = yield* nowSeconds;
    const routes = yield* store.serversOf(account.id);
    const views = yield* Effect.forEach(routes, (route) => serverView(account, route.server_key, route.origin, now), { concurrency: "unbounded" });
    return views.filter((view): view is ServerView => view !== null);
  });
