import type { RouteParam } from "./transport";
import { enterpriseKeys } from "./keys";
import { enterpriseQueryOptions } from "./query-options";
import { isServer } from "@solidjs/web";

import type { LegacyListQuery } from "@mattrax/enterprise-domain/client";

import { legacyListWindow } from "./complete-list";
import type { Enterprise } from "./clients";

/** Applications, their installers, assignments and storefronts. */
export const createApplicationsQueries = (api: Enterprise) => {
  return {
  applications: (tenantId: RouteParam, query?: LegacyListQuery) =>
    enterpriseQueryOptions({
      queryKey: [...enterpriseKeys.applications(tenantId), ...legacyListWindow(query)],
      queryFn: () => api.listApplications(tenantId, query),
      enabled: Boolean(tenantId) && !isServer,
    }),
  applicationCompliance: (tenantId: RouteParam, applicationId: string) =>
    enterpriseQueryOptions({
      queryKey: enterpriseKeys.applicationCompliance(tenantId, applicationId),
      queryFn: () => api.getApplicationCompliance(tenantId, applicationId),
      enabled: Boolean(tenantId && applicationId) && !isServer,
    }),
  softwareCompliance: (tenantId: RouteParam) =>
    enterpriseQueryOptions({
      queryKey: enterpriseKeys.softwareCompliance(tenantId),
      queryFn: () => api.getSoftwareCompliance(tenantId),
      enabled: Boolean(tenantId) && !isServer,
    }),
  application: (tenantId: RouteParam, id: RouteParam) =>
    enterpriseQueryOptions({
      queryKey: enterpriseKeys.application(tenantId, id),
      queryFn: () => api.getApplication(tenantId, id),
      enabled: Boolean(tenantId && id) && !isServer,
    }),
  };
};
