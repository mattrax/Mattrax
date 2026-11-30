import type { RouteParam } from "./transport";
import { enterpriseKeys } from "./keys";
import { enterpriseQueryOptions } from "./query-options";
import { infiniteQueryOptions } from "@tanstack/solid-query";
import type { InfiniteData } from "@tanstack/solid-query";
import { isServer } from "@solidjs/web";
import type { PolicyDeploymentProgressResponse } from "@mattrax/enterprise-domain/client";

import type { Enterprise } from "./clients";

/** Policies, assignments, deployments and mobileconfig helpers. */
export const createPoliciesQueries = (api: Enterprise) => {
  return {
  policyAssignments: (tenantId: RouteParam, id: RouteParam) =>
    enterpriseQueryOptions({
      queryKey: enterpriseKeys.policyAssignments(tenantId, id),
      queryFn: () => api.getPolicyAssignments(tenantId, id),
      enabled: Boolean(tenantId && id) && !isServer,
    }),
  policyScope: (tenantId: RouteParam, id: RouteParam) =>
    enterpriseQueryOptions({
      queryKey: enterpriseKeys.policyScope(tenantId, id),
      queryFn: () => api.getPolicyScope(tenantId, id),
      enabled: Boolean(tenantId && id) && !isServer,
    }),
  policyDeployment: (
    tenantId: RouteParam,
    id: RouteParam,
    version: string | number,
    options: { limit?: number; offset?: number } = {},
  ) =>
    enterpriseQueryOptions({
      queryKey: enterpriseKeys.policyDeployment(
        tenantId,
        id,
        version,
        options.limit ?? 50,
        options.offset ?? 0,
      ),
      queryFn: () => api.getPolicyDeploymentDevices(tenantId, id, version, options),
      enabled: Boolean(tenantId && id) && !isServer,
    }),
  /** The device fan-out for one policy version, appended page by page. */
  policyDeploymentPages: (
    tenantId: RouteParam,
    id: RouteParam,
    version: string | number,
    limit = 50,
  ) =>
    infiniteQueryOptions<
      PolicyDeploymentProgressResponse,
      Error,
      InfiniteData<PolicyDeploymentProgressResponse>,
      readonly unknown[],
      number
    >({
      queryKey: enterpriseKeys.policyDeployment(tenantId, id, version, limit, 0),
      queryFn: ({ pageParam }) =>
        api.getPolicyDeploymentDevices(tenantId, id, version, {
          limit,
          offset: pageParam,
        }),
      initialPageParam: 0,
      getNextPageParam: (lastPage, _pages, lastPageParam) => {
        const next = lastPage.nextOffset;

        return next !== null && next !== undefined && next > lastPageParam ? next : undefined;
      },
      enabled: Boolean(tenantId && id) && !isServer,
    }),
  };
};
