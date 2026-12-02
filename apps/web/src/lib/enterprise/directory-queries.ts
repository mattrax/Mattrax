import type { RouteParam } from "./transport";
import { enterpriseKeys } from "./keys";
import { enterpriseQueryOptions } from "./query-options";
import { isServer } from "@solidjs/web";

import type { LegacyListQuery } from "@mattrax/enterprise-domain/client";

import { legacyListWindow } from "./complete-list";
import type { Enterprise } from "./clients";

/** Directory users, Apple identities, SSO, SCIM and directory sync. */
export const createDirectoryQueries = (api: Enterprise) => {
  return {
  sso: (tenantId: RouteParam) =>
    enterpriseQueryOptions({
      queryKey: enterpriseKeys.sso(tenantId),
      queryFn: () => api.getSsoConfig(tenantId),
      enabled: Boolean(tenantId),
    }),
  directory: (tenantId: RouteParam, query?: LegacyListQuery) =>
    enterpriseQueryOptions({
      queryKey: [...enterpriseKeys.directory(tenantId), ...legacyListWindow(query)],
      queryFn: () => api.listDirectory(tenantId, query),
      enabled: Boolean(tenantId) && !isServer,
    }),
  users: (tenantId: RouteParam, query?: LegacyListQuery) =>
    enterpriseQueryOptions({
      queryKey: [...enterpriseKeys.users(tenantId), ...legacyListWindow(query)],
      queryFn: () => api.listUsers(tenantId, query),
      enabled: Boolean(tenantId) && !isServer,
    }),
  user: (tenantId: RouteParam, userId: RouteParam) =>
    enterpriseQueryOptions({
      queryKey: enterpriseKeys.user(tenantId, userId),
      queryFn: () => api.getUser(tenantId, userId),
      enabled: Boolean(tenantId && userId) && !isServer,
    }),
  userMergeCandidates: (tenantId: RouteParam, userId: RouteParam) =>
    enterpriseQueryOptions({
      queryKey: enterpriseKeys.userMergeCandidates(tenantId, userId),
      queryFn: () => api.listUserMergeCandidates(tenantId, userId),
      enabled: Boolean(tenantId && userId) && !isServer,
    }),
  userMergePreview: (tenantId: RouteParam, userId: RouteParam, sourceIds: ReadonlyArray<string>) =>
    enterpriseQueryOptions({
      queryKey: enterpriseKeys.userMergePreview(tenantId, userId, sourceIds),
      queryFn: () => api.previewDirectoryUserMerge(tenantId, userId, sourceIds),
      enabled: Boolean(tenantId && userId) && sourceIds.length > 0 && !isServer,
    }),
  entraCompliance: (tenantId: RouteParam) =>
    enterpriseQueryOptions({
      queryKey: enterpriseKeys.entraCompliance(tenantId),
      queryFn: () => api.getEntraCompliance(tenantId),
      enabled: Boolean(tenantId) && !isServer,
    }),
  entraCompliancePreview: (
    tenantId: RouteParam,
    deviceId?: string,
    page?: { readonly limit?: number; readonly offset?: number },
  ) =>
    enterpriseQueryOptions({
      queryKey: enterpriseKeys.entraCompliancePreview(tenantId, deviceId, page),
      queryFn: () => api.previewEntraCompliance(tenantId, deviceId, page),
      enabled: Boolean(tenantId) && !isServer,
    }),
  directorySync: (tenantId: RouteParam) =>
    enterpriseQueryOptions({
      queryKey: enterpriseKeys.directorySync(tenantId),
      queryFn: () => api.getEntraDirectorySync(tenantId),
      enabled: Boolean(tenantId) && !isServer,
    }),
  googleDirectorySync: (tenantId: RouteParam) =>
    enterpriseQueryOptions({
      queryKey: enterpriseKeys.googleDirectorySync(tenantId),
      queryFn: () => api.getGoogleDirectorySync(tenantId),
      enabled: Boolean(tenantId) && !isServer,
    }),
  domains: (tenantId: RouteParam) =>
    enterpriseQueryOptions({
      queryKey: enterpriseKeys.domains(tenantId),
      queryFn: () => api.listEntraDomains(tenantId),
      enabled: Boolean(tenantId) && !isServer,
    }),
  scim: (tenantId: RouteParam) =>
    enterpriseQueryOptions({
      queryKey: enterpriseKeys.scim(tenantId),
      queryFn: () => api.listScimTokens(tenantId),
      enabled: Boolean(tenantId),
    }),
  };
};
