import type { RouteParam } from "./transport";
import { enterpriseKeys } from "./keys";
import { enterpriseQueryOptions } from "./query-options";
import { isServer } from "@solidjs/web";
import type { SecurityEventAction, SecurityEventSeverity } from "@mattrax/enterprise-domain/client";
import type { Enterprise } from "./clients";

/** Endpoint-protection fleet view, detections and per-device card. */
export const createSecurityQueries = (api: Enterprise) => {
  return {
    securityOverview: (tenantId: RouteParam) =>
      enterpriseQueryOptions({
        queryKey: enterpriseKeys.securityOverview(tenantId),
        queryFn: () => api.getSecurityOverview(tenantId),
        enabled: Boolean(tenantId) && !isServer,
      }),
    securityEvents: (
      tenantId: RouteParam,
      query: {
        severity?: SecurityEventSeverity;
        action?: SecurityEventAction;
        deviceId?: string;
        limit?: number;
      } = {},
    ) =>
      enterpriseQueryOptions({
        queryKey: enterpriseKeys.securityEvents(tenantId, query),
        queryFn: () => api.listSecurityEvents(tenantId, query),
        enabled: Boolean(tenantId) && !isServer,
      }),
    deviceSecurity: (tenantId: RouteParam, id: RouteParam) =>
      enterpriseQueryOptions({
        queryKey: enterpriseKeys.deviceSecurity(tenantId, id),
        queryFn: () => api.getDeviceSecurity(tenantId, id),
        enabled: Boolean(tenantId && id) && !isServer,
      }),
  };
};
