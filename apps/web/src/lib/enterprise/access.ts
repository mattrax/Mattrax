import { AccountId, RoleId, ScopeTagId } from "@mattrax/crypto";
import type { RouteParam } from "./transport";
import { required, endpoint, attributeEndpoint, download } from "./transport";
import type { AuditSearchQuery, CreateTenantRoleRequest, CreateApprovalPolicyRequest, PatchApprovalPolicyRequest, ApprovalRequestQuery, ListTenantInvitationsQuery, PatchTenantRoleRequest } from "@mattrax/enterprise-domain/client";

/** Members, invitations, roles, scope tags, approvals and audit history. */
export const createAccessClient = () => ({
  exportAuditLogDownload: (tenantId: RouteParam, query: Record<string, string> = {}) => {
    const suffix = new URLSearchParams(query).toString();

    return download(
      () =>
        `/api/v1/tenants/${encodeURIComponent(required(tenantId, "tenantId"))}/audit/export${suffix ? "?" + suffix : ""}`,
      { stepUp: false },
    );
  },
  getTenantSecurity: (tenantId: RouteParam) =>
    endpoint((api) =>
      api.getTenantSecurity({ params: { tenantId: required(tenantId, "tenantId") } }),
    ),
  patchTenantSecurity: (tenantId: RouteParam, payload: { requireMfa: boolean }) =>
    endpoint(
      (api) =>
        api.patchTenantSecurity({
          params: { tenantId: required(tenantId, "tenantId") },
          payload,
        }),
      { stepUp: "tenant-mfa-policy" },
    ),
  listAuditLog: (tenantId: RouteParam) =>
    endpoint((api) => api.listAuditLog({ params: { tenantId: required(tenantId, "tenantId") } })),
  searchAuditLog: (tenantId: RouteParam, query: AuditSearchQuery = {}) =>
    endpoint((api) =>
      api.searchAuditLog({ params: { tenantId: required(tenantId, "tenantId") }, query }),
    ),
  listAccounts: (tenantId: RouteParam) =>
    endpoint((api) =>
      api.listTenantAccounts({ params: { tenantId: required(tenantId, "tenantId") } }),
    ),
  inviteAccount: (
    tenantId: RouteParam,
    payload: {
      email: string;
      role?: string;
      roleId?: string | null;
      scopeTagIds?: ReadonlyArray<string>;
    },
  ) =>
    endpoint((api) =>
      api.inviteTenantAccount({
        params: { tenantId: required(tenantId, "tenantId") },
        payload: {
          ...payload,
          roleId: payload.roleId == null ? payload.roleId : RoleId.fromParam(payload.roleId),
          scopeTagIds: payload.scopeTagIds?.map((id) => ScopeTagId.fromParam(id)),
        },
      }),
    ),
  listInvitations: (tenantId: RouteParam, query: ListTenantInvitationsQuery = {}) =>
    endpoint((api) =>
      api.listTenantInvitations({
        params: { tenantId: required(tenantId, "tenantId") },
        query,
      }),
    ),
  invitationOptions: (tenantId: RouteParam) =>
    endpoint((api) =>
      api.getTenantInvitationOptions({ params: { tenantId: required(tenantId, "tenantId") } }),
    ),
  resendInvitation: (tenantId: RouteParam, invitationId: RouteParam) =>
    endpoint((api) =>
      api.resendTenantInvitation({
        params: {
          tenantId: required(tenantId, "tenantId"),
          invitationId: required(invitationId, "invitationId"),
        },
      }),
    ),
  cancelInvitation: (tenantId: RouteParam, invitationId: RouteParam) =>
    endpoint((api) =>
      api.cancelTenantInvitation({
        params: {
          tenantId: required(tenantId, "tenantId"),
          invitationId: required(invitationId, "invitationId"),
        },
      }),
    ),
  /** Public preview of an invitation token; safe to call while signed out. */
  previewInvitation: (token: string) =>
    endpoint((api) => api.previewInvitation({ query: { token } })),
  /** Accept an invitation for the signed-in account. */
  acceptInvitation: (token: string) =>
    endpoint((api) => api.acceptInvitation({ payload: { token } })),
  getOwnershipTransfer: (tenantId: RouteParam) =>
    endpoint((api) =>
      api.getTenantOwnershipTransfer({ params: { tenantId: required(tenantId, "tenantId") } }),
    ),
  requestOwnershipTransfer: (tenantId: RouteParam, targetAccountId: string) =>
    endpoint((api) =>
      api.requestTenantOwnershipTransfer({
        params: { tenantId: required(tenantId, "tenantId") },
        payload: { targetAccountId: AccountId.fromParam(targetAccountId) },
      }),
    ),
  cancelOwnershipTransfer: (tenantId: RouteParam) =>
    endpoint((api) =>
      api.cancelTenantOwnershipTransfer({ params: { tenantId: required(tenantId, "tenantId") } }),
    ),
  /** Public preview of an ownership-transfer token; safe while signed out. */
  previewOwnershipTransfer: (token: string) =>
    endpoint((api) => api.previewTenantOwnershipTransfer({ query: { token } })),
  /** Accept an ownership transfer for the signed-in target account. */
  acceptOwnershipTransfer: (token: string) =>
    endpoint((api) => api.acceptTenantOwnershipTransfer({ payload: { token } })),
  patchAccount: (
    tenantId: RouteParam,
    accountId: RouteParam,
    payload: { role?: string; roleId?: string | null },
  ) =>
    endpoint((api) =>
      api.patchTenantAccount({
        params: {
          tenantId: required(tenantId, "tenantId"),
          accountId: required(accountId, "accountId"),
        },
        payload: {
          ...payload,
          roleId: payload.roleId == null ? payload.roleId : RoleId.fromParam(payload.roleId),
        },
      }),
    ),
  /** Change several members to the same built-in or custom role. */
  patchAccountRoles: (
    tenantId: RouteParam,
    payload: { accountIds: string[]; role?: string; roleId?: string | null },
  ) =>
    attributeEndpoint((api) =>
      api.patchTenantAccountRoles({
        params: { tenantId: required(tenantId, "tenantId") },
        payload: {
          ...payload,
          accountIds: payload.accountIds.map((id) => AccountId.fromParam(id)),
          roleId: payload.roleId == null ? payload.roleId : RoleId.fromParam(payload.roleId),
        },
      }),
    ),
  listRoles: (tenantId: RouteParam) =>
    endpoint((api) =>
      api.listTenantRoles({ params: { tenantId: required(tenantId, "tenantId") } }),
    ),
  listScopeTags: (tenantId: RouteParam) =>
    endpoint((api) => api.listScopeTags({ params: { tenantId: required(tenantId, "tenantId") } })),
  createScopeTag: (tenantId: RouteParam, payload: { name: string; description?: string | null }) =>
    endpoint((api) =>
      api.createScopeTag({
        params: { tenantId: required(tenantId, "tenantId") },
        payload,
      }),
    ),
  patchScopeTag: (
    tenantId: RouteParam,
    tagId: RouteParam,
    payload: { name?: string; description?: string | null },
  ) =>
    endpoint((api) =>
      api.patchScopeTag({
        params: {
          tenantId: required(tenantId, "tenantId"),
          tagId: required(tagId, "tagId"),
        },
        payload,
      }),
    ),
  deleteScopeTag: (tenantId: RouteParam, tagId: RouteParam) =>
    endpoint((api) =>
      api.deleteScopeTag({
        params: {
          tenantId: required(tenantId, "tenantId"),
          tagId: required(tagId, "tagId"),
        },
      }),
    ),
  listScopeTagAssignments: (
    tenantId: RouteParam,
    resourceType: "device" | "group" | "policy" | "application" | "script" | "dashboard",
    resourceIds?: ReadonlyArray<string>,
  ) =>
    endpoint((api) =>
      api.listScopeTagAssignments({
        params: { tenantId: required(tenantId, "tenantId") },
        query: {
          resourceType,
          ...(resourceIds && resourceIds.length > 0 ? { resourceIds: resourceIds.join(",") } : {}),
        },
      }),
    ),
  setScopeTagAssignments: (
    tenantId: RouteParam,
    payload: {
      resourceType: "device" | "group" | "policy" | "application" | "script" | "dashboard";
      resourceIds: ReadonlyArray<string>;
      tagIds: ReadonlyArray<string>;
    },
  ) =>
    endpoint((api) =>
      api.setScopeTagAssignments({
        params: { tenantId: required(tenantId, "tenantId") },
        payload: {
          ...payload,
          tagIds: payload.tagIds.map((id) => ScopeTagId.fromParam(id)),
        },
      }),
    ),
  setMemberScopeTags: (
    tenantId: RouteParam,
    accountId: RouteParam,
    tagIds: ReadonlyArray<string>,
  ) =>
    endpoint((api) =>
      api.setMemberScopeTags({
        params: {
          tenantId: required(tenantId, "tenantId"),
          accountId: required(accountId, "accountId"),
        },
        payload: { tagIds: tagIds.map((id) => ScopeTagId.fromParam(id)) },
      }),
    ),
  listApprovalPolicies: (tenantId: RouteParam) =>
    endpoint((api) =>
      api.listApprovalPolicies({ params: { tenantId: required(tenantId, "tenantId") } }),
    ),
  createApprovalPolicy: (tenantId: RouteParam, payload: CreateApprovalPolicyRequest) =>
    endpoint((api) =>
      api.createApprovalPolicy({
        params: { tenantId: required(tenantId, "tenantId") },
        payload,
      }),
    ),
  patchApprovalPolicy: (
    tenantId: RouteParam,
    policyId: RouteParam,
    payload: PatchApprovalPolicyRequest,
  ) =>
    endpoint((api) =>
      api.patchApprovalPolicy({
        params: {
          tenantId: required(tenantId, "tenantId"),
          policyId: required(policyId, "policyId"),
        },
        payload,
      }),
    ),
  deleteApprovalPolicy: (tenantId: RouteParam, policyId: RouteParam) =>
    endpoint((api) =>
      api.deleteApprovalPolicy({
        params: {
          tenantId: required(tenantId, "tenantId"),
          policyId: required(policyId, "policyId"),
        },
      }),
    ),
  listApprovalRequests: (tenantId: RouteParam, query: ApprovalRequestQuery = {}) =>
    endpoint((api) =>
      api.listApprovalRequests({
        params: { tenantId: required(tenantId, "tenantId") },
        query,
      }),
    ),
  approveApprovalRequest: (tenantId: RouteParam, approvalId: RouteParam, note?: string) =>
    endpoint((api) =>
      api.approveApprovalRequest({
        params: {
          tenantId: required(tenantId, "tenantId"),
          approvalId: required(approvalId, "approvalId"),
        },
        payload: { note: note && note.trim().length > 0 ? note.trim() : null },
      }),
    ),
  rejectApprovalRequest: (tenantId: RouteParam, approvalId: RouteParam, note: string) =>
    endpoint((api) =>
      api.rejectApprovalRequest({
        params: {
          tenantId: required(tenantId, "tenantId"),
          approvalId: required(approvalId, "approvalId"),
        },
        payload: { note },
      }),
    ),
  cancelApprovalRequest: (tenantId: RouteParam, approvalId: RouteParam) =>
    endpoint((api) =>
      api.cancelApprovalRequest({
        params: {
          tenantId: required(tenantId, "tenantId"),
          approvalId: required(approvalId, "approvalId"),
        },
      }),
    ),
  createRole: (tenantId: RouteParam, payload: CreateTenantRoleRequest) =>
    endpoint((api) =>
      api.createTenantRole({ params: { tenantId: required(tenantId, "tenantId") }, payload }),
    ),
  patchRole: (tenantId: RouteParam, roleId: RouteParam, payload: PatchTenantRoleRequest) =>
    endpoint((api) =>
      api.patchTenantRole({
        params: {
          tenantId: required(tenantId, "tenantId"),
          roleId: required(roleId, "roleId"),
        },
        payload,
      }),
    ),
  deleteRole: (tenantId: RouteParam, roleId: RouteParam) =>
    endpoint((api) =>
      api.deleteTenantRole({
        params: {
          tenantId: required(tenantId, "tenantId"),
          roleId: required(roleId, "roleId"),
        },
      }),
    ),
  removeAccount: (tenantId: RouteParam, accountId: RouteParam) =>
    endpoint((api) =>
      api.removeTenantAccount({
        params: {
          tenantId: required(tenantId, "tenantId"),
          accountId: required(accountId, "accountId"),
        },
      }),
    ),
});
