import type { RouteParam } from "./transport";
import { enterpriseKeys } from "./keys";
import { enterpriseQueryOptions } from "./query-options";
import { isServer } from "@solidjs/web";

import type { Enterprise } from "./clients";

/** Device groups and their membership. */
export const createGroupsQueries = (api: Enterprise) => {
  return {
  groupScope: (tenantId: RouteParam, id: RouteParam) =>
    enterpriseQueryOptions({
      queryKey: enterpriseKeys.groupScope(tenantId, id),
      queryFn: () => api.getGroupScope(tenantId, id),
      enabled: Boolean(tenantId && id) && !isServer,
    }),
  };
};
