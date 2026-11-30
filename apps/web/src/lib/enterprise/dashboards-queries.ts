import type { RouteParam } from "./transport";
import { enterpriseKeys } from "./keys";
import { enterpriseQueryOptions } from "./query-options";
import { isServer } from "@solidjs/web";

import type { Enterprise } from "./clients";

/** Dashboards, widgets, saved queries and reports. */
export const createDashboardsQueries = (api: Enterprise) => {
  return {
  dashboards: (tenantId: RouteParam) =>
    enterpriseQueryOptions({
      queryKey: enterpriseKeys.dashboards(tenantId),
      queryFn: () => api.listDashboards(tenantId),
      enabled: Boolean(tenantId) && !isServer,
    }),
  /**
   * The overview checklist. It is the overview's one extra request, and it is
   * kept fresh on every mount because the steps are derived from resources the
   * user may have just created on another page.
   */
  dashboard: (tenantId: RouteParam, id: RouteParam) =>
    enterpriseQueryOptions({
      queryKey: enterpriseKeys.dashboard(tenantId, id),
      queryFn: () => api.getDashboard(tenantId, id),
      enabled: Boolean(tenantId && id) && !isServer,
    }),
  dashboardReports: (tenantId: RouteParam, dashboardId: RouteParam) =>
    enterpriseQueryOptions({
      queryKey: enterpriseKeys.dashboardReports(tenantId, dashboardId),
      queryFn: () => api.listDashboardReports(tenantId, dashboardId),
      enabled: Boolean(tenantId && dashboardId) && !isServer,
    }),
  dashboardReportRuns: (tenantId: RouteParam, dashboardId: RouteParam, reportId: RouteParam) =>
    enterpriseQueryOptions({
      queryKey: enterpriseKeys.dashboardReportRuns(tenantId, dashboardId, reportId),
      queryFn: () => api.listDashboardReportRuns(tenantId, dashboardId, reportId),
      enabled: Boolean(tenantId && dashboardId && reportId) && !isServer,
    }),
  };
};
