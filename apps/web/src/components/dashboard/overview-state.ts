import type { TenantOverviewResponse } from "@mattrax/enterprise-domain/client";

/** The overview response as the page needs to render it. */
export type OverviewState = "pending" | "error" | "empty" | "ready";

/**
 * Classify the single overview query.
 *
 * The endpoint returns the default dashboard (or null for a fresh tenant), its
 * widget results and the banner rollups together, so the page no longer has a
 * list -> detail -> widget waterfall to reason about. An empty dashboard is a
 * settled response, not a pending one: the built-in preview is only correct
 * once the server says the tenant has no dashboards.
 *
 * A paused query (offline, retrying) has no data either and stays pending on
 * purpose: the skeleton is the only truthful state until the response arrives,
 * and the shell's connection notice owns the offline explanation.
 */
export function overviewState(query: {
  readonly data: TenantOverviewResponse | undefined;
  readonly isPending: boolean;
  readonly error: unknown;
}): OverviewState {
  // Check pending before touching `data`: reading an unsettled query's data
  // suspends the render, and the skeleton could never paint.
  if (query.isPending) return "pending";

  // Stale data wins over a failed background refetch: keep the dashboard the
  // person was reading instead of replacing it with an error page.
  if (query.data) return query.data.dashboard ? "ready" : "empty";

  if (query.error !== undefined && query.error !== null) return "error";

  return "pending";
}
