import { Schema } from "effect";
import { DeviceHealthSummaryResponse } from "./Device.js";
import { Dashboard, DashboardQueryBatchResponse } from "./dashboard.js";

/**
 * The tenant overview in one response.
 *
 * The overview used to fan out: a dashboards list, a dashboard detail, a
 * health summary and one dashboard-query batch. Each widget batch and the
 * health summary also loaded the fleet independently, so a cold page paid for
 * several whole-fleet reads before it could paint.
 *
 * This response carries the same payloads, derived from one fleet snapshot in
 * one request. `dashboard` is the default dashboard (or the first by name);
 * `widgets.results` is aligned with that dashboard's non-markdown widgets in
 * layout order. When the tenant has no dashboards the response carries the
 * built-in preview instead, so the first visit is still one request.
 *
 * The health summary is null when the caller may read dashboards but not
 * devices: the banners that consume it are hidden exactly as they were when
 * their separate query was permission-gated.
 */
export const TenantOverviewResponse = Schema.Struct({
  health: Schema.NullOr(DeviceHealthSummaryResponse),
  dashboard: Schema.NullOr(Dashboard),
  widgets: DashboardQueryBatchResponse,
});

export type TenantOverviewResponse = typeof TenantOverviewResponse.Type;
