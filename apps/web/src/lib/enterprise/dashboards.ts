import { WidgetId } from "@mattrax/crypto";
import type { RouteParam } from "./transport";
import { required, endpoint, dashboardEndpoint } from "./transport";
import type { DashboardQueryRequest, DashboardReportFormat, CreateDashboardReportRequest, PatchDashboardReportRequest, DashboardSummary, CreateDashboardWidgetRequest, PatchDashboardWidgetRequest } from "@mattrax/enterprise-domain/client";

/** Dashboards, widgets, saved queries and reports. */
export const createDashboardsClient = () => ({
  /** The overview's dashboard, health rollup and widgets in one request. */
  getTenantOverview: (tenantId: RouteParam) =>
    dashboardEndpoint((api) =>
      api.getTenantOverview({ params: { tenantId: required(tenantId, "tenantId") } }),
    ),
  listDashboards: (tenantId: RouteParam) =>
    endpoint((api) => api.listDashboards({ params: { tenantId: required(tenantId, "tenantId") } })),
  createDashboard: (
    tenantId: RouteParam,
    payload: {
      name: string;
      description?: string | null;
      icon?: "devices" | "it" | "school" | "business" | null;
      iconUrl?: string | null;
      template?: "overview";
    },
  ) =>
    endpoint((api) =>
      api.createDashboard({ params: { tenantId: required(tenantId, "tenantId") }, payload }),
    ),
  getDashboard: (tenantId: RouteParam, id: RouteParam) =>
    endpoint((api) =>
      api.getDashboard({
        params: {
          tenantId: required(tenantId, "tenantId"),
          dashboardId: required(id, "dashboardId"),
        },
      }),
    ),
  patchDashboard: (
    tenantId: RouteParam,
    id: RouteParam,
    payload: Partial<
      Pick<DashboardSummary, "name" | "description" | "icon" | "iconUrl" | "isDefault">
    >,
  ) =>
    endpoint((api) =>
      api.patchDashboard({
        params: {
          tenantId: required(tenantId, "tenantId"),
          dashboardId: required(id, "dashboardId"),
        },
        payload,
      }),
    ),
  deleteDashboard: (tenantId: RouteParam, id: RouteParam) =>
    endpoint((api) =>
      api.deleteDashboard({
        params: {
          tenantId: required(tenantId, "tenantId"),
          dashboardId: required(id, "dashboardId"),
        },
      }),
    ),
  createDashboardWidget: (
    tenantId: RouteParam,
    dashboardId: RouteParam,
    payload: CreateDashboardWidgetRequest,
  ) =>
    endpoint((api) =>
      api.createDashboardWidget({
        params: {
          tenantId: required(tenantId, "tenantId"),
          dashboardId: required(dashboardId, "dashboardId"),
        },
        payload,
      }),
    ),
  patchDashboardWidget: (
    tenantId: RouteParam,
    dashboardId: RouteParam,
    widgetId: RouteParam,
    payload: PatchDashboardWidgetRequest,
  ) =>
    endpoint((api) =>
      api.patchDashboardWidget({
        params: {
          tenantId: required(tenantId, "tenantId"),
          dashboardId: required(dashboardId, "dashboardId"),
          widgetId: required(widgetId, "widgetId"),
        },
        payload,
      }),
    ),
  deleteDashboardWidget: (tenantId: RouteParam, dashboardId: RouteParam, widgetId: RouteParam) =>
    endpoint((api) =>
      api.deleteDashboardWidget({
        params: {
          tenantId: required(tenantId, "tenantId"),
          dashboardId: required(dashboardId, "dashboardId"),
          widgetId: required(widgetId, "widgetId"),
        },
      }),
    ),
  patchDashboardLayout: (
    tenantId: RouteParam,
    dashboardId: RouteParam,
    widgets: ReadonlyArray<{ id: string; x?: number; y?: number; w?: number; h?: number }>,
  ) =>
    endpoint((api) =>
      api.patchDashboardLayout({
        params: {
          tenantId: required(tenantId, "tenantId"),
          dashboardId: required(dashboardId, "dashboardId"),
        },
        payload: {
          widgets: widgets.map((widget) => ({ ...widget, id: WidgetId.fromParam(widget.id) })),
        },
      }),
    ),
  queryDashboard: (tenantId: RouteParam, payload: DashboardQueryRequest) =>
    endpoint((api) =>
      api.queryDashboard({ params: { tenantId: required(tenantId, "tenantId") }, payload }),
    ),
  queryDashboardBatch: (tenantId: RouteParam, queries: ReadonlyArray<DashboardQueryRequest>) =>
    dashboardEndpoint((api) =>
      api.queryDashboardBatch({
        params: { tenantId: required(tenantId, "tenantId") },
        payload: { queries: [...queries] },
      }),
    ),
  listDashboardReports: (tenantId: RouteParam, dashboardId: RouteParam) =>
    dashboardEndpoint((api) =>
      api.listDashboardReports({
        params: {
          tenantId: required(tenantId, "tenantId"),
          dashboardId: required(dashboardId, "dashboardId"),
        },
      }),
    ),
  createDashboardReport: (
    tenantId: RouteParam,
    dashboardId: RouteParam,
    payload: CreateDashboardReportRequest,
  ) =>
    dashboardEndpoint((api) =>
      api.createDashboardReport({
        params: {
          tenantId: required(tenantId, "tenantId"),
          dashboardId: required(dashboardId, "dashboardId"),
        },
        payload,
      }),
    ),
  patchDashboardReport: (
    tenantId: RouteParam,
    dashboardId: RouteParam,
    reportId: RouteParam,
    payload: PatchDashboardReportRequest,
  ) =>
    dashboardEndpoint((api) =>
      api.patchDashboardReport({
        params: {
          tenantId: required(tenantId, "tenantId"),
          dashboardId: required(dashboardId, "dashboardId"),
          reportId: required(reportId, "reportId"),
        },
        payload,
      }),
    ),
  deleteDashboardReport: (tenantId: RouteParam, dashboardId: RouteParam, reportId: RouteParam) =>
    dashboardEndpoint((api) =>
      api.deleteDashboardReport({
        params: {
          tenantId: required(tenantId, "tenantId"),
          dashboardId: required(dashboardId, "dashboardId"),
          reportId: required(reportId, "reportId"),
        },
      }),
    ),
  sendDashboardReport: (tenantId: RouteParam, dashboardId: RouteParam, reportId: RouteParam) =>
    dashboardEndpoint((api) =>
      api.sendDashboardReport({
        params: {
          tenantId: required(tenantId, "tenantId"),
          dashboardId: required(dashboardId, "dashboardId"),
          reportId: required(reportId, "reportId"),
        },
      }),
    ),
  listDashboardReportRuns: (tenantId: RouteParam, dashboardId: RouteParam, reportId: RouteParam) =>
    dashboardEndpoint((api) =>
      api.listDashboardReportRuns({
        params: {
          tenantId: required(tenantId, "tenantId"),
          dashboardId: required(dashboardId, "dashboardId"),
          reportId: required(reportId, "reportId"),
        },
      }),
    ),
  downloadDashboardReport: (
    tenantId: RouteParam,
    dashboardId: RouteParam,
    format: DashboardReportFormat = "csv",
  ) =>
    dashboardEndpoint((api) =>
      api.exportDashboardReport({
        params: {
          tenantId: required(tenantId, "tenantId"),
          dashboardId: required(dashboardId, "dashboardId"),
        },
        query: { format },
      }),
    ),
  /** Returns CSV text; callers turn it into a file download. */
});
