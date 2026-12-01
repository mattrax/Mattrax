import type { RouteParam } from "./transport";
import { enterpriseKeys } from "./keys";
import { enterpriseQueryOptions } from "./query-options";
import type { Enterprise } from "./clients";

export const createSidebarQueries = (api: Enterprise) => ({
  sidebarPreference: (tenantId: RouteParam) =>
    enterpriseQueryOptions({
      queryKey: enterpriseKeys.sidebarPreference(tenantId),
      queryFn: () => api.getSidebarPreference(tenantId),
      enabled: Boolean(tenantId),
    }),
});
