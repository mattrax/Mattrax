import { Effect } from "effect";
import { isHosted } from "../platform/hosting";
import { DAY, nowSeconds } from "../platform/common";
import { Connections } from "./connections";
import type { AccessAccount } from "./protocol";
import { TenantStore } from "./tenant-store";
import type { Account } from "../trust/tokens";

export const ACCESS_TIMEOUT_MS = 3000;
export const ROUTE_MAX_AGE_SECONDS = 90 * DAY;

export const accessAccount = (account: Account): AccessAccount => ({
  sub: account.id,
  email: account.email,
  email_verified: account.emailVerified,
  name: account.name,
});

export const recordRoute = (accountId: string, keyId: string) =>
  Effect.gen(function* () {
    const store = yield* TenantStore;
    yield* store.recordRoute(accountId, keyId, yield* nowSeconds);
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
      readonly server_key: string;
      readonly origin: string;
      readonly hosted: boolean;
      readonly tenants: readonly TenantView[];
    }
  | { readonly status: "offline"; readonly server_key: string; readonly origin: string | null };

export interface ServerViewDecision {
  readonly view: ServerView | null;
  readonly forget: boolean;
}

export const serverViewFrom = (
  keyId: string,
  origin: string | null,
  answer: { readonly tenants: readonly { readonly tenant_id: string; readonly name: string; readonly permissions: readonly string[] }[] } | null,
  hosted: boolean,
): ServerViewDecision => {
  const offline: ServerView = { status: "offline", server_key: keyId, origin };
  if (origin === null || answer === null) return { view: offline, forget: false };
  if (answer.tenants.length === 0) return { view: null, forget: true };
  const tenants = answer.tenants
    .map((tenant): TenantView => ({ tenant_id: tenant.tenant_id, name: tenant.name, permissions: tenant.permissions }))
    .sort((a, b) => a.name.localeCompare(b.name) || a.tenant_id.localeCompare(b.tenant_id));
  return {
    view: { status: "connected", server_key: keyId, origin, hosted, tenants } satisfies ServerView,
    forget: false,
  };
};

const serverView = (account: Account, keyId: string) =>
  Effect.gen(function* () {
    const connections = yield* Connections;
    const origin = yield* connections.origin(keyId);
    const answer =
      origin === null
        ? null
        : yield* askAccess(keyId, account).pipe(
            Effect.catchTag("ServerRequestFailed", (error) => Effect.logInfo("A server did not answer access", { keyId, error: error.error }).pipe(Effect.as(null))),
          );
    const decision = serverViewFrom(keyId, origin, answer, yield* isHosted(keyId));
    if (decision.forget) {
      const store = yield* TenantStore;
      yield* store.forgetRoute(account.id, keyId);
    }
    return decision.view;
  });

export const myTenants = (account: Account) =>
  Effect.gen(function* () {
    const store = yield* TenantStore;
    const keys = yield* store.routesOf(account.id);
    const views = yield* Effect.forEach(keys, (keyId) => serverView(account, keyId), { concurrency: "unbounded" });
    return views.filter((view) => view !== null);
  });
