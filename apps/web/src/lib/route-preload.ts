import type { RoutePreloadFuncArgs } from "@solidjs/router";
import type { MeResponse, Permission, TenantInfo } from "@mattrax/enterprise-domain/client";
import { enterpriseKeys, resolveActiveTenant } from "~/lib/enterprise";
import { preloadPage } from "~/lib/page-data";
import { tenantPermissions } from "~/lib/permissions";
import { queryClient } from "~/lib/query-client";

export type PreloadLoader = {
  /** The loader only runs when the cached membership grants this permission. */
  permission?: Permission;
  /** The loader only runs when the cached membership grants at least one of these. */
  anyPermission?: ReadonlyArray<Permission>;
  /** The loader only runs when the cached membership grants every one of these. */
  allPermissions?: ReadonlyArray<Permission>;
  /**
   * Skip this loader for the router's `"preload"` intent, which covers hover,
   * focus, touch and viewport/idle warming. Bulk collections (devices, groups,
   * the directory) can be a whole fleet; they wait for navigation, or for the
   * picker that reads them to actually open.
   */
  skipOnHover?: boolean;
  // oxlint-disable-next-line quality/no-unknown-returns -- the preload only awaits settlement.
  load: () => Promise<unknown>;
};

/** The cached shell me query, or undefined before the session is warm. */
export const cachedMe = (): MeResponse | undefined =>
  queryClient.getQueryData<MeResponse>(enterpriseKeys.me());

/**
 * Warm a tenant page's queries only for roles that may read them.
 *
 * On hover the router already has me in cache; without it we skip the warm
 * instead of sending a request that the layout would disable or the API would
 * reject with 403.
 */
export function preloadPageWithPermissions(
  args: RoutePreloadFuncArgs,
  loaders: ReadonlyArray<PreloadLoader>,
): Promise<void> | undefined {
  if (args.intent === "initial") return;

  const me = queryClient.getQueryData<{ tenants: readonly TenantInfo[] }>(enterpriseKeys.me());
  const permissions = me ? tenantPermissions(resolveActiveTenant(me, args.params.tenantId)) : null;

  if (!permissions) return;

  return preloadPage(
    loaders.flatMap((loader) => {
      if (loader.skipOnHover && args.intent === "preload") return [];
      if (loader.permission && !permissions.has(loader.permission)) return [];
      if (
        loader.anyPermission &&
        !loader.anyPermission.some((permission) => permissions.has(permission))
      )
        return [];
      if (loader.allPermissions?.some((permission) => !permissions.has(permission))) return [];

      return [loader.load];
    }),
  );
}

/**
 * Account pages sit outside a tenant, so their reads only need a signed-in
 * session. Wait for the cached shell before warming anything.
 */
export function preloadAccountPage(
  args: RoutePreloadFuncArgs,
  // oxlint-disable-next-line quality/no-unknown-returns -- the preload only awaits settlement.
  loaders: ReadonlyArray<() => Promise<unknown>>,
): Promise<void> | undefined {
  if (args.intent === "initial" || !cachedMe()) return;

  return preloadPage(loaders);
}
