import type { DashboardListResponse, DashboardSummary } from "@mattrax/enterprise-domain/client";

/** The dashboards list as the overview page needs to render it. */
export type OverviewListState = "pending" | "error" | "empty" | "ready";

/**
 * Classify the dashboards query for the overview.
 *
 * The built-in preview is only correct for a settled, empty list. Using it as
 * the pending fallback flashes a whole fake dashboard and its "Create from this
 * layout" action before anyone knows whether an Overview already exists, so an
 * in-flight query must stay pending even though it has no data yet.
 */
export function overviewListState(query: {
  readonly data: DashboardListResponse | undefined;
  readonly isPending: boolean;
  readonly error: unknown;
}): OverviewListState {
  if (query.data) return query.data.dashboards.length > 0 ? "ready" : "empty";

  if (!query.isPending && query.error !== undefined && query.error !== null) return "error";

  return "pending";
}

/** The dashboard the overview shows: the default, else the first one. */
export function overviewSummary(
  dashboards: ReadonlyArray<DashboardSummary>,
): DashboardSummary | undefined {
  return dashboards.find((dashboard) => dashboard.isDefault) ?? dashboards[0];
}
