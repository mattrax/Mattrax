import type { RouteParam } from "./transport";
import { required, endpoint, attributeEndpoint, userEndpoint, identityEndpoint } from "./transport";
import { DeviceId, GroupId, ProfileId, TokenId, UserId } from "@mattrax/crypto";
import type { AppleUserActionName } from "@mattrax/enterprise-domain/client";
import type {
  AutopilotImportRequest,
  CreateAutopilotProfileRequest,
  EntraComplianceRule,
  LegacyListQuery,
  UpdateAutopilotProfileRequest,
} from "@mattrax/enterprise-domain/client";
import { COMPLETE_LIST_PAGE } from "./search";

/** Directory users, Apple identities, SSO, SCIM and directory sync. */
export const createDirectoryClient = () => ({
  listDirectory: (tenantId: RouteParam, query: LegacyListQuery = COMPLETE_LIST_PAGE) =>
    endpoint((api) =>
      api.listDirectory({ params: { tenantId: required(tenantId, "tenantId") }, query }),
    ),
  /** Directory people in this tenant, with group and (permitted) device counts. */
  listUsers: (tenantId: RouteParam, query: LegacyListQuery = COMPLETE_LIST_PAGE) =>
    userEndpoint((api) =>
      api.listUsers({ params: { tenantId: required(tenantId, "tenantId") }, query }),
    ),
  /** One directory person, their groups, devices and policy assignments. */
  getUser: (tenantId: RouteParam, userId: RouteParam) =>
    userEndpoint((api) =>
      api.getUser({
        params: {
          tenantId: required(tenantId, "tenantId"),
          userId: required(userId, "userId"),
        },
      }),
    ),
  /** Set or clear the Apple Account used for Apps & Books user assignment. */
  patchUserAppleAccount: (tenantId: RouteParam, userId: RouteParam, appleAccount: string | null) =>
    userEndpoint((api) =>
      api.patchUserAppleAccount({
        params: {
          tenantId: required(tenantId, "tenantId"),
          userId: required(userId, "userId"),
        },
        payload: { appleAccount },
      }),
    ),
  /** Directory people that likely duplicate this one. */
  listUserMergeCandidates: (tenantId: RouteParam, userId: RouteParam) =>
    userEndpoint((api) =>
      api.listUserMergeCandidates({
        params: {
          tenantId: required(tenantId, "tenantId"),
          userId: required(userId, "userId"),
        },
      }),
    ),
  /** What a merge would move, deduplicate and need confirmed. */
  previewDirectoryUserMerge: (
    tenantId: RouteParam,
    userId: RouteParam,
    sourceIds: ReadonlyArray<string>,
  ) =>
    userEndpoint((api) =>
      api.previewDirectoryUserMerge({
        params: {
          tenantId: required(tenantId, "tenantId"),
          userId: required(userId, "userId"),
        },
        payload: { sourceIds: sourceIds.map((id) => UserId.fromParam(id)) },
      }),
    ),
  /** Fold duplicate directory people into this one. Directory people only. */
  mergeDirectoryUsers: (
    tenantId: RouteParam,
    userId: RouteParam,
    payload: { sourceIds: ReadonlyArray<string>; confirmExternalIdMismatch?: boolean },
  ) =>
    userEndpoint((api) =>
      api.mergeDirectoryUsers({
        params: {
          tenantId: required(tenantId, "tenantId"),
          userId: required(userId, "userId"),
        },
        payload: {
          ...payload,
          sourceIds: payload.sourceIds.map((id) => UserId.fromParam(id)),
        },
      }),
    ),
  /** Add selected directory users to one directory (user) group. */
  addUserGroupMembers: (tenantId: RouteParam, groupId: RouteParam, userIds: string[]) =>
    attributeEndpoint((api) =>
      api.addUserGroupMembers({
        params: {
          tenantId: required(tenantId, "tenantId"),
          groupId: required(groupId, "groupId"),
        },
        payload: { userIds: userIds.map((id) => UserId.fromParam(id)) },
      }),
    ),
  getDeviceUsers: (tenantId: RouteParam, id: RouteParam) =>
    endpoint((api) =>
      api.getDeviceUsers({
        params: {
          tenantId: required(tenantId, "tenantId"),
          id: DeviceId.fromParam(required(id, "id")),
        },
      }),
    ),
  setDeviceUsers: (tenantId: RouteParam, id: RouteParam, userIds: ReadonlyArray<string>) =>
    endpoint((api) =>
      api.setDeviceUsers({
        params: {
          tenantId: required(tenantId, "tenantId"),
          id: DeviceId.fromParam(required(id, "id")),
        },
        payload: { userIds: userIds.map((id) => UserId.fromParam(id)) },
      }),
    ),
  listDeviceAppleUsers: (tenantId: RouteParam, id: RouteParam) =>
    endpoint((api) =>
      api.listDeviceAppleUsers({
        params: {
          tenantId: required(tenantId, "tenantId"),
          id: DeviceId.fromParam(required(id, "id")),
        },
      }),
    ),
  deviceAppleUserAction: (
    tenantId: RouteParam,
    id: RouteParam,
    userId: string,
    action: AppleUserActionName,
  ) =>
    endpoint((api) =>
      api.deviceAppleUserAction({
        params: {
          tenantId: required(tenantId, "tenantId"),
          id: DeviceId.fromParam(required(id, "id")),
          userId,
        },
        payload: { action },
      }),
    ),
  bindAppleUserIdentity: (
    tenantId: RouteParam,
    id: RouteParam,
    platformUserId: string,
    userId: string,
  ) =>
    endpoint((api) =>
      api.bindAppleUserIdentity({
        params: {
          tenantId: required(tenantId, "tenantId"),
          id: DeviceId.fromParam(required(id, "id")),
          userId: platformUserId,
        },
        payload: { userId: UserId.fromParam(userId) },
      }),
    ),
  unbindAppleUserIdentity: (tenantId: RouteParam, id: RouteParam, platformUserId: string) =>
    endpoint((api) =>
      api.unbindAppleUserIdentity({
        params: {
          tenantId: required(tenantId, "tenantId"),
          id: DeviceId.fromParam(required(id, "id")),
          userId: platformUserId,
        },
      }),
    ),
  getEntraCompliance: (tenantId: RouteParam) =>
    identityEndpoint((api) =>
      api.getEntraCompliance({ params: { tenantId: required(tenantId, "tenantId") } }),
    ),
  patchEntraCompliance: (
    tenantId: RouteParam,
    payload: {
      enabled?: boolean;
      platforms?: ReadonlyArray<"macos" | "ios" | "ipados" | "windows" | "android">;
      compliantHealthLevels?: ReadonlyArray<
        "healthy" | "attention" | "missing" | "critical" | "unknown"
      >;
      includeOsPolicy?: boolean;
      unknownIsNonCompliant?: boolean;
      gracePeriodMinutes?: number;
      rules?: ReadonlyArray<EntraComplianceRule>;
      reportWebhook?: boolean;
      reportWindowsGraph?: boolean;
      windowsGraphAcknowledged?: boolean;
      syncIntervalMinutes?: number;
    },
  ) =>
    identityEndpoint((api) =>
      api.patchEntraCompliance({
        params: { tenantId: required(tenantId, "tenantId") },
        payload,
      }),
    ),
  previewEntraCompliance: (
    tenantId: RouteParam,
    deviceId?: string,
    page?: { readonly limit?: number; readonly offset?: number },
  ) =>
    identityEndpoint((api) =>
      api.previewEntraCompliance({
        params: { tenantId: required(tenantId, "tenantId") },
        query: {
          ...(deviceId ? { deviceId } : {}),
          ...(page?.limit !== undefined ? { limit: page.limit } : {}),
          ...(page?.offset !== undefined ? { offset: page.offset } : {}),
        },
      }),
    ),
  syncEntraCompliance: (tenantId: RouteParam) =>
    identityEndpoint((api) =>
      api.syncEntraCompliance({ params: { tenantId: required(tenantId, "tenantId") } }),
    ),
  getEntraDirectorySync: (tenantId: RouteParam) =>
    identityEndpoint((api) =>
      api.getEntraDirectorySync({ params: { tenantId: required(tenantId, "tenantId") } }),
    ),
  patchEntraDirectorySync: (
    tenantId: RouteParam,
    payload: { enabled?: boolean; syncIntervalMinutes?: number },
  ) =>
    identityEndpoint((api) =>
      api.patchEntraDirectorySync({
        params: { tenantId: required(tenantId, "tenantId") },
        payload,
      }),
    ),
  syncEntraDirectory: (tenantId: RouteParam) =>
    identityEndpoint((api) =>
      api.syncEntraDirectory({ params: { tenantId: required(tenantId, "tenantId") } }),
    ),
  getGoogleDirectorySync: (tenantId: RouteParam) =>
    endpoint((api) =>
      api.getGoogleDirectorySync({ params: { tenantId: required(tenantId, "tenantId") } }),
    ),
  patchGoogleDirectorySync: (
    tenantId: RouteParam,
    payload: { enabled?: boolean; syncIntervalMinutes?: number },
  ) =>
    endpoint((api) =>
      api.patchGoogleDirectorySync({
        params: { tenantId: required(tenantId, "tenantId") },
        payload,
      }),
    ),
  putGoogleDirectoryCredentials: (
    tenantId: RouteParam,
    payload: { serviceAccountJson: string; adminEmail: string; customer?: string },
  ) =>
    endpoint((api) =>
      api.putGoogleDirectoryCredentials({
        params: { tenantId: required(tenantId, "tenantId") },
        payload,
      }),
    ),
  deleteGoogleDirectoryCredentials: (tenantId: RouteParam) =>
    endpoint((api) =>
      api.deleteGoogleDirectoryCredentials({
        params: { tenantId: required(tenantId, "tenantId") },
      }),
    ),
  syncGoogleDirectory: (tenantId: RouteParam) =>
    endpoint((api) =>
      api.syncGoogleDirectory({ params: { tenantId: required(tenantId, "tenantId") } }),
    ),
  listEntraDomains: (tenantId: RouteParam) =>
    endpoint((api) =>
      api.listEntraDomains({ params: { tenantId: required(tenantId, "tenantId") } }),
    ),
  refreshEntraDomains: (tenantId: RouteParam) =>
    endpoint((api) =>
      api.refreshEntraDomains({ params: { tenantId: required(tenantId, "tenantId") } }),
    ),
  getAutopilotSettings: (tenantId: RouteParam) =>
    endpoint((api) =>
      api.getAutopilotSettings({ params: { tenantId: required(tenantId, "tenantId") } }),
    ),
  listAutopilotDevices: (tenantId: RouteParam) =>
    endpoint((api) =>
      api.listAutopilotDevices({ params: { tenantId: required(tenantId, "tenantId") } }),
    ),
  importAutopilotDevices: (tenantId: RouteParam, payload: AutopilotImportRequest) =>
    endpoint((api) =>
      api.importAutopilotDevices({
        params: { tenantId: required(tenantId, "tenantId") },
        payload,
      }),
    ),
  syncAutopilotDevices: (tenantId: RouteParam) =>
    endpoint((api) =>
      api.syncAutopilotDevices({ params: { tenantId: required(tenantId, "tenantId") } }),
    ),
  deleteAutopilotDevice: (tenantId: RouteParam, serial: string) =>
    endpoint((api) =>
      api.deleteAutopilotDevice({
        params: { tenantId: required(tenantId, "tenantId"), serial },
      }),
    ),
  listAutopilotProfiles: (tenantId: RouteParam) =>
    endpoint((api) =>
      api.listAutopilotProfiles({ params: { tenantId: required(tenantId, "tenantId") } }),
    ),
  createAutopilotProfile: (tenantId: RouteParam, payload: CreateAutopilotProfileRequest) =>
    endpoint((api) =>
      api.createAutopilotProfile({
        params: { tenantId: required(tenantId, "tenantId") },
        payload,
      }),
    ),
  updateAutopilotProfile: (
    tenantId: RouteParam,
    profileId: string,
    payload: UpdateAutopilotProfileRequest,
  ) =>
    endpoint((api) =>
      api.updateAutopilotProfile({
        params: {
          tenantId: required(tenantId, "tenantId"),
          profileId: ProfileId.fromParam(profileId),
        },
        payload,
      }),
    ),
  assignAutopilotProfile: (tenantId: RouteParam, profileId: string, groupId: string) =>
    endpoint((api) =>
      api.assignAutopilotProfile({
        params: {
          tenantId: required(tenantId, "tenantId"),
          profileId: ProfileId.fromParam(profileId),
        },
        payload: { groupId: GroupId.fromParam(groupId) },
      }),
    ),
  getSsoConfig: (tenantId: RouteParam) =>
    endpoint((api) => api.getSsoConfig({ params: { tenantId: required(tenantId, "tenantId") } })),
  patchSsoConfig: (
    tenantId: RouteParam,
    payload: {
      enabled?: boolean;
      azureTenantId?: string | null;
      autoProvision?: boolean;
      requireMfa?: boolean;
    },
  ) =>
    endpoint(
      (api) =>
        api.patchSsoConfig({ params: { tenantId: required(tenantId, "tenantId") }, payload }),
      { stepUp: "sso-policy" },
    ),
  linkDirectoryUserSso: (tenantId: RouteParam, directoryUserId: RouteParam) =>
    identityEndpoint(
      (api) =>
        api.linkDirectoryUserSso({
          params: {
            tenantId: required(tenantId, "tenantId"),
            id: UserId.fromParam(required(directoryUserId, "id")),
          },
        }),
      { stepUp: "sso-policy" },
    ),
  listScimTokens: (tenantId: RouteParam) =>
    endpoint((api) => api.listScimTokens({ params: { tenantId: required(tenantId, "tenantId") } })),
  createScimToken: (tenantId: RouteParam, payload: { name: string; expiresAt?: string | null }) =>
    endpoint(
      (api) =>
        api.createScimToken({ params: { tenantId: required(tenantId, "tenantId") }, payload }),
      { stepUp: "scim-token-create" },
    ),
  revokeScimToken: (tenantId: RouteParam, tokenId: string) =>
    endpoint((api) =>
      api.revokeScimToken({
        params: { tenantId: required(tenantId, "tenantId"), tokenId: TokenId.fromParam(tokenId) },
      }),
    ),
});
