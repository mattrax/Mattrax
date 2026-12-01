import type { RouteParam } from "./transport";
import { enterpriseKeys } from "./keys";
import { enterpriseQueryOptions } from "./query-options";

import type { Enterprise } from "./clients";

/** Tenant storage and billing. */
export const createBillingQueries = (api: Enterprise) => {
  return {
    storageUsage: (tenantId: RouteParam, refresh = false) =>
      enterpriseQueryOptions({
        queryKey: enterpriseKeys.storageUsage(tenantId),
        queryFn: () => api.storageUsage(tenantId, refresh),
        enabled: Boolean(tenantId),
        // A manual refresh must bypass the query cache's 30-second stale
        // window, otherwise fetchQuery serves the warm page-load result
        // without calling queryFn and the button appears to do nothing.
        ...(refresh ? { staleTime: 0 } : {}),
      }),
    billing: (tenantId: RouteParam) =>
      enterpriseQueryOptions({
        queryKey: enterpriseKeys.billing(tenantId),
        queryFn: () => api.billing(tenantId),
        enabled: Boolean(tenantId),
      }),
    billingInvoices: (tenantId: RouteParam) =>
      enterpriseQueryOptions({
        queryKey: enterpriseKeys.billingInvoices(tenantId),
        queryFn: () => api.billingInvoices(tenantId),
        enabled: Boolean(tenantId),
      }),
  };
};
