import type { RoutePreloadFuncArgs } from "@solidjs/router";
import { preloadPageWithPermissions } from "~/lib/route-preload";
import type { PreloadLoader } from "~/lib/route-preload";

/**
 * Warm a settings page's queries only for roles that may read them.
 *
 * The settings tabs share the dashboard preload helper; the wrapper keeps the
 * settings call sites named after the surface they warm.
 */
export function preloadSettingsPage(
  args: RoutePreloadFuncArgs,
  loaders: ReadonlyArray<PreloadLoader>,
): Promise<void> | undefined {
  return preloadPageWithPermissions(args, loaders);
}
