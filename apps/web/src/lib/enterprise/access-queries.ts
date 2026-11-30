import type { RouteParam } from "./transport";
import { enterpriseKeys } from "./keys";
import { enterpriseQueryOptions } from "./query-options";
import { infiniteQueryOptions } from "@tanstack/solid-query";
import type { InfiniteData } from "@tanstack/solid-query";
import { isServer } from "@solidjs/web";
import type { AuditSearchQuery, AuditSearchResponse, ApprovalRequestQuery } from "@mattrax/enterprise-domain/client";

import type { Enterprise } from "./clients";

/** Members, invitations, roles, approvals and audit history. */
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
