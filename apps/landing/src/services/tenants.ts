import { Effect } from "effect";
import { isHosted } from "./billing";
import { DAY, nowSeconds } from "./common";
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

export const recordRoute = (accountId: string, origin: string) =>
  Effect.gen(function* () {
    const store = yield* TenantStore;
    yield* store.recordRoute(accountId, origin, yield* nowSeconds);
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

export type ServerView =
  | {
      readonly status: "connected";
      readonly origin: string;
      readonly server_key: string;
      readonly hosted: boolean;
      readonly tenants: readonly TenantView[];
    }
  | { readonly status: "offline" | "conflict"; readonly origin: string };

export const announcingKeys = (origin: string) =>
  Effect.gen(function* () {
    const store = yield* TenantStore;
    const connections = yield* Connections;
    const candidates = yield* store.announcersOf(origin);
    const live = yield* Effect.forEach(candidates, (keyId) => Effect.map(connections.origin(keyId), (announced) => (announced === origin ? keyId : null)), {
      concurrency: "unbounded",
    });
    return live.filter((keyId): keyId is string => keyId !== null);
  });

const serverView = (account: Account, origin: string) =>
  Effect.gen(function* () {
    const keys = yield* announcingKeys(origin);
    if (keys.length > 1) return { status: "conflict", origin } satisfies ServerView;
    const offline: ServerView = { status: "offline", origin };
    const keyId = keys[0];
    if (keyId === undefined) return offline;
    const answer = yield* askAccess(keyId, account).pipe(
      Effect.catchTag("ServerRequestFailed", (error) => Effect.logInfo("A server did not answer access", { keyId, error: error.error }).pipe(Effect.as(null))),
    );
    if (answer === null) return offline;
    if (answer.tenants.length === 0) {
      const store = yield* TenantStore;
      yield* store.forgetRoute(account.id, origin);
      return null;
    }
    const tenants = answer.tenants
      .map((tenant): TenantView => ({ tenant_id: tenant.tenant_id, name: tenant.name, permissions: tenant.permissions }))
      .sort((a, b) => a.name.localeCompare(b.name) || a.tenant_id.localeCompare(b.tenant_id));
    return { status: "connected", origin, server_key: keyId, hosted: yield* isHosted(keyId), tenants } satisfies ServerView;
  });

export const myTenants = (account: Account) =>
  Effect.gen(function* () {
    const store = yield* TenantStore;
    const origins = yield* store.routesOf(account.id);
    const views = yield* Effect.forEach(origins, (origin) => serverView(account, origin), { concurrency: "unbounded" });
    return views.filter((view) => view !== null);
  });
