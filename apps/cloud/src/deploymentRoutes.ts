import { Effect } from "effect";
import { HttpRouter, HttpServerRequest, HttpServerResponse } from "effect/http";
import type { Schema } from "effect";
import { Db } from "@mattrax/enterprise-core";
import { EnterpriseAuth } from "@mattrax/enterprise-domain";
import { authorizeTenantPermission } from "@mattrax/enterprise-api";
import type { DeploymentUpdateResult, DeploymentUpdateService } from "./deploymentUpdate.js";

/**
 * Self-hosted deployment status.
 *
 * These are deliberately raw routes rather than contract endpoints: they are
 * deployment-scoped (there is no tenant in the path) but still require a signed
 * in member with `tenant.read` on the tenant named by `?tenantId=`. The web
 * dashboard passes the tenant it is already displaying.
 */

export const UPDATE_CHECK_LIMIT = 10;

export const UPDATE_GET_LIMIT = 30;

export const UPDATE_CHECK_WINDOW_MS = 60_000;

/** Keep the fixed-window maps from growing with every account that ever checked. */
export const UPDATE_LIMIT_STORE_SWEEP_THRESHOLD = 256;

export type UpdateCheckCounter = {
  readonly count: number;
  readonly resetAt: number;
};

export type UpdateCheckLimitStore = Map<string, UpdateCheckCounter>;

export type UpdateCheckLimit = {
  readonly allowed: boolean;
  readonly retryAfterSeconds: number;
};

const updateCheckStore: UpdateCheckLimitStore = new Map();

const updateGetStore: UpdateCheckLimitStore = new Map();

const sweepExpiredCounters = (store: UpdateCheckLimitStore, now: number): void => {
  if (store.size <= UPDATE_LIMIT_STORE_SWEEP_THRESHOLD) return;

  for (const [key, counter] of store) if (counter.resetAt <= now) store.delete(key);
};

/**
 * Fixed-window counters for the button. Exact for the single-container
 * self-hosted host; a Worker isolate would only see its own copy, but the
 * endpoint is disabled when hosted.
 */
export const consumeUpdateCheckLimit = (
  store: UpdateCheckLimitStore,
  key: string,
  now: number,
  limit: number = UPDATE_CHECK_LIMIT,
): UpdateCheckLimit => {
  sweepExpiredCounters(store, now);

  const current = store.get(key);

  if (!current || current.resetAt <= now) {
    store.set(key, { count: 1, resetAt: now + UPDATE_CHECK_WINDOW_MS });

    return { allowed: true, retryAfterSeconds: 0 };
  }

  if (current.count >= limit)
    return {
      allowed: false,
      retryAfterSeconds: Math.max(1, Math.ceil((current.resetAt - now) / 1_000)),
    };

  store.set(key, { count: current.count + 1, resetAt: current.resetAt });

  return { allowed: true, retryAfterSeconds: 0 };
};

export type DeploymentUpdateRoutesOptions = {
  /** Hosted deployments hide the feature entirely. */
  readonly disabled: boolean;
  readonly service: DeploymentUpdateService;
};

const json = (body: Schema.Json, status = 200, headers: Record<string, string> = {}) =>
  HttpServerResponse.jsonUnsafe(body, {
    status,
    headers: { "cache-control": "no-store", ...headers },
  });

const tenantIdFrom = (request: HttpServerRequest.HttpServerRequest): string | undefined =>
  new URL(request.url, "http://localhost").searchParams.get("tenantId")?.trim() || undefined;

const authorize = (
  request: Request,
  tenantId: string,
): Effect.Effect<
  | { readonly allowed: true; readonly accountId: string }
  | { readonly allowed: false; readonly status: 401 | 403 | 404; readonly message: string },
  never,
  Db | EnterpriseAuth
> =>
  Effect.gen(function* () {
    const db = yield* Db;
    const auth = yield* EnterpriseAuth;

    return yield* authorizeTenantPermission({
      db,
      auth,
      tenantId,
      request,
      permission: "tenant.read",
      action: "view deployment updates",
    });
  });

const check = (
  service: DeploymentUpdateService,
  options: { readonly force?: boolean } = {},
): Effect.Effect<DeploymentUpdateResult> => Effect.promise(() => service.check(options));

export const deploymentUpdateRoutes = (options: DeploymentUpdateRoutesOptions) => {
  const get = (request: HttpServerRequest.HttpServerRequest) =>
    Effect.gen(function* () {
      if (options.disabled) return json({ error: "Not Found" }, 404);

      const tenantId = tenantIdFrom(request);

      if (!tenantId) return json({ error: "Missing tenant" }, 400);

      const webRequest = yield* HttpServerRequest.toWeb(request);
      const authorization = yield* authorize(webRequest, tenantId);

      if (!authorization.allowed)
        return json({ error: authorization.message }, authorization.status);

      const limit = consumeUpdateCheckLimit(
        updateGetStore,
        `deployment-update-get:${authorization.accountId}`,
        Date.now(),
        UPDATE_GET_LIMIT,
      );

      if (!limit.allowed)
        return json({ error: "Too many update checks. Try again shortly." }, 429, {
          "retry-after": String(limit.retryAfterSeconds),
        });

      return json(yield* check(options.service));
    });

  const post = (request: HttpServerRequest.HttpServerRequest) =>
    Effect.gen(function* () {
      if (options.disabled) return json({ error: "Not Found" }, 404);

      const tenantId = tenantIdFrom(request);

      if (!tenantId) return json({ error: "Missing tenant" }, 400);

      // Key the bucket on the authenticated account, not an IP that several
      // people can share. The global API limiter still protects unauthenticated
      // traffic; this limit only stops one signed-in account pressing the
      // button in a loop.
      const webRequest = yield* HttpServerRequest.toWeb(request);
      const authorization = yield* authorize(webRequest, tenantId);

      if (!authorization.allowed)
        return json({ error: authorization.message }, authorization.status);

      const limit = consumeUpdateCheckLimit(
        updateCheckStore,
        `deployment-update-check:${authorization.accountId}`,
        Date.now(),
      );

      if (!limit.allowed)
        return json({ error: "Too many update checks. Try again shortly." }, 429, {
          "retry-after": String(limit.retryAfterSeconds),
        });

      return json(yield* check(options.service, { force: true }));
    });

  return [
    HttpRouter.add("GET", "/api/deployment/update", get),
    HttpRouter.add("POST", "/api/deployment/update/check", post),
  ] as const;
};
