import type { RouteParam } from "./transport";
import { required, endpoint } from "./transport";

/** Tenant storage and billing. */
export const createBillingClient = () => ({
  storageUsage: (tenantId: RouteParam, refresh = false) =>
    endpoint((api) =>
      api.storageUsage({
        params: { tenantId: required(tenantId, "tenantId") },
        query: refresh ? { refresh: true } : {},
      }),
    ),
  billing: (tenantId: RouteParam) =>
    endpoint((api) => api.billing({ params: { tenantId: required(tenantId, "tenantId") } })),
  billingPortal: (tenantId: RouteParam, returnUrl: string) =>
    endpoint(
      (api) =>
        api.billingPortal({
          params: { tenantId: required(tenantId, "tenantId") },
          payload: { returnUrl },
        }),
      { stepUp: "billing-portal" },
    ),
  billingCheckout: (tenantId: RouteParam, trialDays?: number) =>
    endpoint(
      (api) =>
        api.billingCheckout({
          params: { tenantId: required(tenantId, "tenantId") },
          payload: trialDays === undefined ? {} : { trialDays },
        }),
      { stepUp: "billing-portal" },
    ),
  billingInvoices: (tenantId: RouteParam) =>
    endpoint((api) =>
      api.billingInvoices({ params: { tenantId: required(tenantId, "tenantId") } }),
    ),
});
