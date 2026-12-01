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
