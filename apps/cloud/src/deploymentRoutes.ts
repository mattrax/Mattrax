import { Effect } from "effect";
import { HttpRouter, HttpServerRequest, HttpServerResponse } from "effect/http";
import type { Schema } from "effect";
import { Db } from "@mattrax/enterprise-core";
import { EnterpriseAuth } from "@mattrax/enterprise-domain";
import { authorizeTenantPermission } from "@mattrax/enterprise-api";
import { clientKey } from "@mattrax/cloud-services";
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

export const UPDATE_CHECK_WINDOW_MS = 60_000;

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

/**
 * Fixed-window counters for the button. Exact for the single-container
 * self-hosted host; a Worker isolate would only see its own copy, but the
 * endpoint is disabled when hosted.
 */
export const consumeUpdateCheckLimit = (
  store: UpdateCheckLimitStore,
  key: string,
  now: number,
): UpdateCheckLimit => {
  const current = store.get(key);

  if (!current || current.resetAt <= now) {
    store.set(key, { count: 1, resetAt: now + UPDATE_CHECK_WINDOW_MS });

    return { allowed: true, retryAfterSeconds: 0 };
  }

  if (current.count >= UPDATE_CHECK_LIMIT)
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
  readonly trustForwarded: boolean;
};

const json = (body: Schema.Json, status = 200, headers: Record<string, string> = {}) =>
  HttpServerResponse.jsonUnsafe(body, {
    status,
    headers: { "cache-control": "no-store", ...headers },
  });

const tenantIdFrom = (request: HttpServerRequest.HttpServerRequest): string | undefined =>
  new URL(request.url, "http://localhost").searchParams.get("tenantId")?.trim() || undefined;

const authorize = (
  request: HttpServerRequest.HttpServerRequest,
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
      headers: request.headers,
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

      const authorization = yield* authorize(request, tenantId);

      if (!authorization.allowed)
        return json({ error: authorization.message }, authorization.status);

      return json(yield* check(options.service));
    });

  const post = (request: HttpServerRequest.HttpServerRequest) =>
    Effect.gen(function* () {
      if (options.disabled) return json({ error: "Not Found" }, 404);

      const tenantId = tenantIdFrom(request);

      if (!tenantId) return json({ error: "Missing tenant" }, 400);

      // Charge the cheap limiter before the session lookup and membership
      // query so a retry loop cannot turn into database load.
      const webRequest = yield* HttpServerRequest.toWeb(request);
      const limit = consumeUpdateCheckLimit(
        updateCheckStore,
        `deployment-update-check:${clientKey(webRequest, {
          trustForwarded: options.trustForwarded,
        })}`,
        Date.now(),
      );

      if (!limit.allowed)
        return json({ error: "Too many update checks. Try again shortly." }, 429, {
          "retry-after": String(limit.retryAfterSeconds),
        });

      const authorization = yield* authorize(request, tenantId);

      if (!authorization.allowed)
        return json({ error: authorization.message }, authorization.status);

      return json(yield* check(options.service, { force: true }));
    });

  return [
    HttpRouter.add("GET", "/api/deployment/update", get),
    HttpRouter.add("POST", "/api/deployment/update/check", post),
  ];
};
