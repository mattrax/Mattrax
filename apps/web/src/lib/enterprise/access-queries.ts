import type { RouteParam } from "./transport";
import { enterpriseKeys } from "./keys";
import { enterpriseQueryOptions } from "./query-options";
import { infiniteQueryOptions } from "@tanstack/solid-query";
import type { InfiniteData } from "@tanstack/solid-query";
import { isServer } from "@solidjs/web";
import type { AuditSearchQuery, AuditSearchResponse, ApprovalRequestQuery } from "@mattrax/enterprise-domain/client";

import type { Enterprise } from "./clients";

/** Members, invitations, roles, scope tags, approvals and audit history. */
export const createAccessQueries = (api: Enterprise) => {
  return {
  approvalPolicies: (tenantId: RouteParam) =>
    enterpriseQueryOptions({
      queryKey: enterpriseKeys.approvalPolicies(tenantId),
      queryFn: () => api.listApprovalPolicies(tenantId),
      enabled: Boolean(tenantId),
    }),
  approvalRequests: (tenantId: RouteParam, query: ApprovalRequestQuery = {}) =>
    enterpriseQueryOptions({
      queryKey: enterpriseKeys.approvalRequests(tenantId, query),
      queryFn: () => api.listApprovalRequests(tenantId, query),
      enabled: Boolean(tenantId),
    }),
  auditLog: (tenantId: RouteParam) =>
    enterpriseQueryOptions({
      queryKey: enterpriseKeys.auditLog(tenantId),
      queryFn: () => api.listAuditLog(tenantId),
      enabled: Boolean(tenantId),
    }),
  /** Cursor-paged audit search shared by the settings page and its preload. */
  auditSearch: (tenantId: RouteParam, filters: AuditSearchQuery = {}) =>
    infiniteQueryOptions<
      AuditSearchResponse,
      Error,
      InfiniteData<AuditSearchResponse>,
      readonly unknown[],
      string | undefined
    >({
      queryKey: enterpriseKeys.auditSearch(tenantId, filters),
      queryFn: ({ pageParam }) =>
        api.searchAuditLog(tenantId, { ...filters, cursor: pageParam }),
      initialPageParam: undefined,
      getNextPageParam: (lastPage) => lastPage.nextCursor ?? undefined,
      enabled: Boolean(tenantId) && !isServer,
    }),
  /**
   * Server-paginated group list. Pages are offset-based and appended, so the
   * table can load more without re-reading the rows already on screen.
   */
  roles: (tenantId: RouteParam) =>
    enterpriseQueryOptions({
      queryKey: enterpriseKeys.roles(tenantId),
      queryFn: () => api.listRoles(tenantId),
      enabled: Boolean(tenantId),
    }),
  scopeTags: (tenantId: RouteParam) =>
    enterpriseQueryOptions({
      queryKey: enterpriseKeys.scopeTags(tenantId),
      queryFn: () => api.listScopeTags(tenantId),
      enabled: Boolean(tenantId),
    }),
  scopeTagAssignments: (
    tenantId: RouteParam,
    resourceType: "device" | "group" | "policy" | "application" | "script" | "dashboard",
    resourceIds?: ReadonlyArray<string>,
  ) =>
    enterpriseQueryOptions({
      queryKey: enterpriseKeys.scopeTagAssignments(tenantId, resourceType, resourceIds?.join(",")),
      queryFn: async () => {
        if (!resourceIds || resourceIds.length === 0)
          return api.listScopeTagAssignments(tenantId, resourceType);

        // The endpoint bounds one query at 200 ids. Merge the chunks so a
        // select-all-matching editor sees every resource, not just the first
        // page.
        const byResource = new Map<string, Array<string>>();

        for (let index = 0; index < resourceIds.length; index += 200) {
          const page = await api.listScopeTagAssignments(
            tenantId,
            resourceType,
            resourceIds.slice(index, index + 200),
          );

          for (const assignment of page.assignments) {
            const tags = byResource.get(assignment.resourceId) ?? [];

            for (const tagId of assignment.tagIds) if (!tags.includes(tagId)) tags.push(tagId);
            byResource.set(assignment.resourceId, tags);
          }
        }

        return {
          assignments: [...byResource.entries()].map(([resourceId, tagIds]) => ({
            resourceType,
            resourceId,
            tagIds,
          })),
        };
      },
      enabled: Boolean(tenantId),
    }),
  accounts: (tenantId: RouteParam) =>
    enterpriseQueryOptions({
      queryKey: enterpriseKeys.accounts(tenantId),
      queryFn: () => api.listAccounts(tenantId),
      enabled: Boolean(tenantId),
    }),
  invitations: (tenantId: RouteParam) =>
    enterpriseQueryOptions({
      queryKey: enterpriseKeys.invitations(tenantId),
      queryFn: () => api.listInvitations(tenantId),
      enabled: Boolean(tenantId),
    }),
  invitationOptions: (tenantId: RouteParam) =>
    enterpriseQueryOptions({
      queryKey: enterpriseKeys.invitationOptions(tenantId),
      queryFn: () => api.invitationOptions(tenantId),
      enabled: Boolean(tenantId),
    }),
  ownershipTransfer: (tenantId: RouteParam) =>
    enterpriseQueryOptions({
      queryKey: enterpriseKeys.ownershipTransfer(tenantId),
      queryFn: () => api.getOwnershipTransfer(tenantId),
      enabled: Boolean(tenantId),
    }),
  tenantSecurity: (tenantId: RouteParam) =>
    enterpriseQueryOptions({
      queryKey: enterpriseKeys.tenantSecurity(tenantId),
      queryFn: () => api.getTenantSecurity(tenantId),
      enabled: Boolean(tenantId),
    }),
  };
};
