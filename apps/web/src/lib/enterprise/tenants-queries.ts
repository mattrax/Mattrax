import type { RouteParam, EnterpriseRequestContext } from "./transport";
import { enterpriseKeys } from "./keys";
import { enterpriseQueryOptions } from "./query-options";
import { isServer } from "@solidjs/web";

import type { Enterprise } from "./clients";

/** Tenants, backups, import/export, cutover and onboarding. */
export const createTenantsQueries = (api: Enterprise) => {
  return {
  tenants: () =>
    enterpriseQueryOptions({
      queryKey: enterpriseKeys.tenants(),
      queryFn: () => api.listTenants(),
    }),
  tenant: (tenantId: RouteParam) =>
    enterpriseQueryOptions({
      queryKey: enterpriseKeys.tenant(tenantId),
      queryFn: () => api.getTenant(tenantId),
      enabled: Boolean(tenantId),
    }),
  backups: (tenantId: RouteParam) =>
    enterpriseQueryOptions({
      queryKey: enterpriseKeys.backups(tenantId),
      queryFn: () => api.listTenantBackups(tenantId),
      enabled: Boolean(tenantId),
    }),
  attributes: (tenantId: RouteParam) =>
    enterpriseQueryOptions({
      queryKey: enterpriseKeys.attributes(tenantId),
      queryFn: () => api.listAttributes(tenantId),
      enabled: Boolean(tenantId),
    }),
  enrollmentQuestions: (tenantId: RouteParam) =>
    enterpriseQueryOptions({
      queryKey: enterpriseKeys.enrollmentQuestions(tenantId),
      queryFn: () => api.listEnrollmentQuestions(tenantId),
      enabled: Boolean(tenantId),
    }),
  policyVariables: (tenantId: RouteParam) =>
    enterpriseQueryOptions({
      queryKey: enterpriseKeys.policyVariables(tenantId),
      queryFn: () => api.getPolicyVariables(tenantId),
      enabled: Boolean(tenantId),
    }),
  onboarding: (tenantId: RouteParam, context: EnterpriseRequestContext = {}) =>
    enterpriseQueryOptions({
      queryKey: enterpriseKeys.onboarding(tenantId),
      queryFn: () => api.getTenantOnboarding(tenantId, context),
      enabled: Boolean(tenantId) && !isServer,
      staleTime: 0,
      refetchOnMount: "always",
    }),
  };
};
