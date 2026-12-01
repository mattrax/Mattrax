import type {
  Dashboard,
  DashboardListResponse,
  DashboardSummary,
} from "@mattrax/enterprise-domain/client";

/** The dashboards list as the overview page needs to render it. */
export type OverviewListState = "pending" | "error" | "empty" | "ready";

/**
 * Classify the dashboards query for the overview.
 *
 * The built-in preview is only correct for a settled, empty list. Using it as
 * the pending fallback flashes a whole fake dashboard and its "Create from this
 * layout" action before anyone knows whether an Overview already exists, so an
 * in-flight query must stay pending even though it has no data yet.
 *
 * A paused query (offline, retrying) has no data either and stays pending on
 * purpose: the skeleton is the only truthful state until the list arrives, and
 * the shell's connection notice owns the offline explanation.
 */
export function overviewListState(query: {
  readonly data: DashboardListResponse | undefined;
  readonly isPending: boolean;
  readonly error: unknown;
}): OverviewListState {
  // Check pending before touching `data`: reading an unsettled query's data
  // suspends the render, and the skeleton could never paint.
  if (query.isPending) return "pending";

  // Stale data wins over a failed background refetch: keep the dashboard the
  // person was reading instead of replacing it with an error page.
  if (query.data) return query.data.dashboards.length > 0 ? "ready" : "empty";

  if (query.error !== undefined && query.error !== null) return "error";

  return "pending";
}

/** The dashboard the overview shows: the default, else the first one. */
export function overviewSummary(
  dashboards: ReadonlyArray<DashboardSummary>,
): DashboardSummary | undefined {
  return dashboards.find((dashboard) => dashboard.isDefault) ?? dashboards[0];
}

/**
 * Detail data included with the list response. When the overview's dashboard
 * arrives with its widgets, seeding the detail query from it removes the
 * list -> detail round trip that delayed the grid and its widget batch.
 */
export function overviewDashboard(summary: DashboardSummary | undefined): Dashboard | undefined {
  const widgets = summary?.widgets;

  if (!summary || !widgets) return undefined;

  return { ...summary, widgets };
}
