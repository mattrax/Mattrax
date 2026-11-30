import type { RouteParam } from "./transport";
import { enterpriseKeys } from "./keys";
import { enterpriseQueryOptions } from "./query-options";

import type { Enterprise } from "./clients";

/** MDM enrollment, APNs, ABM, VPP, Android Enterprise and SCEP. */
export const createEnrollmentQueries = (api: Enterprise) => {
  return {
  enrollment: (tenantId: RouteParam) =>
    enterpriseQueryOptions({
      queryKey: enterpriseKeys.enrollment(tenantId),
      queryFn: () => api.getTenantEnrollment(tenantId),
      enabled: Boolean(tenantId),
    }),
  appleByod: (tenantId: RouteParam) =>
    enterpriseQueryOptions({
      queryKey: enterpriseKeys.appleByod(tenantId),
      queryFn: () => api.getAppleByodConfig(tenantId),
      enabled: Boolean(tenantId),
    }),
  enrollmentAttempts: (tenantId: RouteParam, limit = 20) =>
    enterpriseQueryOptions({
      queryKey: enterpriseKeys.enrollmentAttempts(tenantId, limit),
      queryFn: () => api.listEnrollmentAttempts(tenantId, limit),
      enabled: Boolean(tenantId),
    }),
  scepCa: (tenantId: RouteParam) =>
    enterpriseQueryOptions({
      queryKey: enterpriseKeys.scepCa(tenantId),
      queryFn: () => api.getTenantScepCa(tenantId),
      enabled: Boolean(tenantId),
    }),
  publicEnrollment: (id: RouteParam, code?: string) =>
    enterpriseQueryOptions({
      queryKey: ["enterprise", "public-enrollment", id ?? "", code ?? ""] as const,
      queryFn: () => api.getEnrollment(id, code),
      enabled: Boolean(id),
    }),
  };
};
