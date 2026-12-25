import { Effect } from "effect";
import { isHosted } from "./billing";
import { DAY } from "./common";
import { Connections } from "./connections";
import type { AccessAccount } from "./protocol";
import { TenantStore } from "./tenant-store";
import type { Account } from "./tokens";

export const ACCESS_TIMEOUT_MS = 3000;
export const ROUTE_MAX_AGE_SECONDS = 90 * DAY;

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
}

export interface ServerView {
  readonly server_key: string;
  readonly origin: string;
  readonly connected: boolean;
  readonly hosted: boolean;
  readonly tenants: readonly TenantView[];
}

const serverView = (account: Account, keyId: string, origin: string) =>
  Effect.gen(function* () {
    const hosted = yield* isHosted(keyId);
    const answer = yield* askAccess(keyId, account).pipe(
      Effect.catchTag("ServerRequestFailed", (error) => Effect.logInfo("A server did not answer access", { keyId, error: error.error }).pipe(Effect.as(null))),
    );
    const offline: ServerView = { server_key: keyId, origin, connected: false, hosted, tenants: [] };
    if (answer === null) return offline;
    if (answer.tenants.length === 0) {
      const store = yield* TenantStore;
      yield* store.forgetSignIn(account.id, keyId);
      return null;
    }
    const tenants = answer.tenants
      .map((tenant): TenantView => ({ tenant_id: tenant.tenant_id, name: tenant.name, permissions: tenant.permissions }))
      .sort((a, b) => a.name.localeCompare(b.name) || a.tenant_id.localeCompare(b.tenant_id));
    return { server_key: keyId, origin, connected: true, hosted, tenants } satisfies ServerView;
  });

export const myTenants = (account: Account) =>
  Effect.gen(function* () {
    const store = yield* TenantStore;
    const routes = yield* store.serversOf(account.id);
    const views = yield* Effect.forEach(routes, (route) => serverView(account, route.server_key, route.origin), { concurrency: "unbounded" });
    return views.filter((view): view is ServerView => view !== null);
  });
