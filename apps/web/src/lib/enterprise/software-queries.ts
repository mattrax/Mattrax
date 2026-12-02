import type { RouteParam } from "./transport";
import { enterpriseKeys } from "./keys";
import { enterpriseQueryOptions } from "./query-options";
import { isServer } from "@solidjs/web";

import type { Enterprise } from "./clients";

/** Scripts, restricted software and fleet migrations. */
export const createSoftwareQueries = (api: Enterprise) => {
  return {
  fleetMigrations: (tenantId: RouteParam) =>
    enterpriseQueryOptions({
      queryKey: enterpriseKeys.fleetMigrations(tenantId),
      queryFn: () => api.listFleetMigrations(tenantId),
      enabled: Boolean(tenantId) && !isServer,
    }),
  fleetMigration: (tenantId: RouteParam, migrationId: RouteParam) =>
    enterpriseQueryOptions({
      queryKey: enterpriseKeys.fleetMigration(tenantId, migrationId),
      queryFn: () => api.getFleetMigration(tenantId, migrationId),
      enabled: Boolean(tenantId && migrationId) && !isServer,
    }),
  scripts: (tenantId: RouteParam) =>
    enterpriseQueryOptions({
      queryKey: enterpriseKeys.scripts(tenantId),
      queryFn: () => api.listScripts(tenantId),
      enabled: Boolean(tenantId) && !isServer,
    }),
  patchPolicies: (tenantId: RouteParam) =>
    enterpriseQueryOptions({
      queryKey: enterpriseKeys.patchPolicies(tenantId),
      queryFn: () => api.listPatchPolicies(tenantId),
      enabled: Boolean(tenantId) && !isServer,
    }),
  patchPolicy: (tenantId: RouteParam, id: RouteParam) =>
    enterpriseQueryOptions({
      queryKey: enterpriseKeys.patchPolicy(tenantId, id),
      queryFn: () => api.getPatchPolicy(tenantId, id),
      enabled: Boolean(tenantId && id) && !isServer,
    }),
  devicePatchStatus: (tenantId: RouteParam, id: RouteParam) =>
    enterpriseQueryOptions({
      queryKey: enterpriseKeys.devicePatchStatus(tenantId, id),
      queryFn: () => api.getDevicePatchStatus(tenantId, id),
      enabled: Boolean(tenantId && id) && !isServer,
    }),
  restrictedSoftware: (tenantId: RouteParam) =>
    enterpriseQueryOptions({
      queryKey: enterpriseKeys.restrictedSoftware(tenantId),
      queryFn: () => api.listRestrictedSoftware(tenantId),
      enabled: Boolean(tenantId) && !isServer,
    }),
  restrictedSoftwareRule: (tenantId: RouteParam, id: RouteParam) =>
    enterpriseQueryOptions({
      queryKey: enterpriseKeys.restrictedSoftwareRule(tenantId, id),
      queryFn: () => api.getRestrictedSoftware(tenantId, id),
      enabled: Boolean(tenantId && id) && !isServer,
    }),
  restrictedSoftwareViolations: (
    tenantId: RouteParam,
    query: {
      status?: "open" | "resolved";
      platform?: "apple" | "win" | "android";
      ruleId?: string;
    } = {},
  ) =>
    enterpriseQueryOptions({
      queryKey: enterpriseKeys.restrictedSoftwareViolations(tenantId, query),
      queryFn: () => api.listRestrictedSoftwareViolations(tenantId, query),
      enabled: Boolean(tenantId) && !isServer,
    }),
  deviceRestrictedSoftware: (tenantId: RouteParam, id: RouteParam) =>
    enterpriseQueryOptions({
      queryKey: enterpriseKeys.deviceRestrictedSoftware(tenantId, id),
      queryFn: () => api.getDeviceRestrictedSoftware(tenantId, id),
      enabled: Boolean(tenantId && id) && !isServer,
    }),

  script: (tenantId: RouteParam, id: RouteParam) =>
    enterpriseQueryOptions({
      queryKey: enterpriseKeys.script(tenantId, id),
      queryFn: () => api.getScript(tenantId, id),
      enabled: Boolean(tenantId && id) && !isServer,
    }),
  scriptAssignments: (tenantId: RouteParam, id: RouteParam) =>
    enterpriseQueryOptions({
      queryKey: enterpriseKeys.scriptAssignments(tenantId, id),
      queryFn: () => api.getScriptAssignments(tenantId, id),
      enabled: Boolean(tenantId && id) && !isServer,
    }),
  scriptExecutions: (tenantId: RouteParam, id: RouteParam, deviceId?: string) =>
    enterpriseQueryOptions({
      queryKey: enterpriseKeys.scriptExecutions(tenantId, id, deviceId),
      queryFn: () => api.listScriptExecutions(tenantId, id, deviceId),
      enabled: Boolean(tenantId && id) && !isServer,
    }),
  };
};
