import { createAccountQueries } from "./account-queries";
import { createAccessQueries } from "./access-queries";
import { createApplicationsQueries } from "./applications-queries";
import { createBillingQueries } from "./billing-queries";
import { createDashboardsQueries } from "./dashboards-queries";
import { createDevicesQueries } from "./devices-queries";
import { createDirectoryQueries } from "./directory-queries";
import { createEnrollmentQueries } from "./enrollment-queries";
import { createGroupsQueries } from "./groups-queries";
import { createIntegrationsQueries } from "./integrations-queries";
import { createPoliciesQueries } from "./policies-queries";
import { createSearchQueries } from "./search-queries";
import { createSelfServiceQueries } from "./self-service";
import { createSidebarQueries } from "./sidebar-queries";
import { createSecurityQueries } from "./security-queries";
import { createSoftwareQueries } from "./software-queries";
import { createTenantsQueries } from "./tenants-queries";
import { buildMeQueryOptions } from "~/lib/me-options";
import type { Enterprise } from "./clients";
import { enterprise } from "./clients";

/**
 * Query helpers stay grouped with the domain they read. The factory form lets
 * a provider derive queries from substituted clients; the module constant is
 * the compatibility surface for existing imports.
 */
export const createEnterpriseQueries = (api: Enterprise) => {
  return {
    ...createAccountQueries(api),
    ...createTenantsQueries(api),
    ...createSearchQueries(api),
    ...createSidebarQueries(api),
    ...createDashboardsQueries(api),
    ...createDevicesQueries(api),
    ...createGroupsQueries(api),
    ...createPoliciesQueries(api),
    ...createSoftwareQueries(api),
    ...createSecurityQueries(api),
    ...createDirectoryQueries(api),
    ...createApplicationsQueries(api),
    ...createEnrollmentQueries(api),
    ...createAccessQueries(api),
    ...createIntegrationsQueries(api),
    ...createBillingQueries(api),
    ...createSelfServiceQueries(api),
  };
};

export type EnterpriseQueries = ReturnType<typeof createEnterpriseQueries>;

export const meQueryOptions = (userId?: string, enabled = true) =>
  buildMeQueryOptions({ userId, enabled, fetchMe: () => enterprise.me() });

export const enterpriseQueries = createEnterpriseQueries(enterprise);
