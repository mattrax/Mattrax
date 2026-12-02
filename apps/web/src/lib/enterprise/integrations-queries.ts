import type { RouteParam } from "./transport";
import { enterpriseKeys } from "./keys";
import { enterpriseQueryOptions } from "./query-options";
import { isServer } from "@solidjs/web";
import { isCloudDeployment } from "~/lib/deployment-config-store";
import type { WebhookDeliveryQuery } from "@mattrax/enterprise-domain/client";

import type { Enterprise } from "./clients";

/** External integrations queried by the dashboard. */
export const createIntegrationsQueries = (api: Enterprise) => {
  return {
  webhooks: (tenantId: RouteParam) =>
    enterpriseQueryOptions({
      queryKey: enterpriseKeys.webhooks(tenantId),
      queryFn: () => api.listWebhooks(tenantId),
      enabled: Boolean(tenantId) && !isServer,
    }),
  webhookDeliveries: (
    tenantId: RouteParam,
    webhookId: RouteParam,
    filters: Pick<WebhookDeliveryQuery, "event" | "status"> = {},
  ) =>
    enterpriseQueryOptions({
      queryKey: enterpriseKeys.webhookDeliveries(tenantId, webhookId, filters),
      queryFn: () => api.listWebhookDeliveries(tenantId, webhookId, filters),
      enabled: Boolean(tenantId && webhookId) && !isServer,
    }),
  apns: (tenantId: RouteParam) =>
    enterpriseQueryOptions({
      queryKey: enterpriseKeys.apns(tenantId),
      queryFn: () => api.getApns(tenantId),
      enabled: Boolean(tenantId),
    }),
  apnsIdentity: (tenantId: RouteParam) =>
    enterpriseQueryOptions({
      queryKey: enterpriseKeys.apnsIdentity(tenantId),
      queryFn: () => api.getApnsIdentity(tenantId),
      // Hosted Cloud uses its own vendor flow; the self-hosted identity panel
      // is the only consumer of this endpoint.
      enabled: Boolean(tenantId) && !isCloudDeployment(),
      throwOnError: false,
      suspense: false,
    }),
  android: (tenantId: RouteParam) =>
    enterpriseQueryOptions({
      queryKey: enterpriseKeys.android(tenantId),
      queryFn: () => api.getTenantAndroid(tenantId),
      enabled: Boolean(tenantId),
    }),
  abm: (tenantId: RouteParam) =>
    enterpriseQueryOptions({
      queryKey: enterpriseKeys.abm(tenantId),
      queryFn: () => api.getAppleBusinessManager(tenantId),
      enabled: Boolean(tenantId),
    }),
  abmDevices: (tenantId: RouteParam) =>
    enterpriseQueryOptions({
      queryKey: enterpriseKeys.abmDevices(tenantId),
      queryFn: () => api.listAbmDevices(tenantId),
      enabled: Boolean(tenantId),
    }),
  abmDevice: (tenantId: RouteParam, serial: RouteParam) =>
    enterpriseQueryOptions({
      queryKey: enterpriseKeys.abmDevice(tenantId, serial),
      queryFn: () => api.getAbmDevice(tenantId, serial),
      enabled: Boolean(tenantId) && Boolean(serial),
      // A serial that has not been synced from ABM is an expected empty state,
      // not a page-level failure.
      throwOnError: false,
      suspense: false,
    }),
  asm: (tenantId: RouteParam) =>
    enterpriseQueryOptions({
      queryKey: enterpriseKeys.asm(tenantId),
      queryFn: () => api.getAppleSchoolManager(tenantId),
      enabled: Boolean(tenantId),
    }),
  asmDevices: (tenantId: RouteParam) =>
    enterpriseQueryOptions({
      queryKey: enterpriseKeys.asmDevices(tenantId),
      queryFn: () => api.listAsmDevices(tenantId),
      enabled: Boolean(tenantId),
    }),
  asmDevice: (tenantId: RouteParam, serial: RouteParam) =>
    enterpriseQueryOptions({
      queryKey: enterpriseKeys.asmDevice(tenantId, serial),
      queryFn: () => api.getAsmDevice(tenantId, serial),
      enabled: Boolean(tenantId) && Boolean(serial),
      throwOnError: false,
      suspense: false,
    }),
  vpp: (tenantId: RouteParam) =>
    enterpriseQueryOptions({
      queryKey: enterpriseKeys.vpp(tenantId),
      queryFn: () => api.getVpp(tenantId),
      enabled: Boolean(tenantId),
    }),
  vppAssets: (tenantId: RouteParam) =>
    enterpriseQueryOptions({
      queryKey: enterpriseKeys.vppAssets(tenantId),
      queryFn: () => api.listVppAssets(tenantId),
      enabled: Boolean(tenantId),
    }),
  vppFleet: (tenantId: RouteParam) =>
    enterpriseQueryOptions({
      queryKey: enterpriseKeys.vppFleet(tenantId),
      queryFn: () => api.listVppFleet(tenantId),
      enabled: Boolean(tenantId),
    }),
  vppAssignments: (tenantId: RouteParam) =>
    enterpriseQueryOptions({
      queryKey: enterpriseKeys.vppAssignments(tenantId),
      queryFn: () => api.listVppAssignments(tenantId),
      enabled: Boolean(tenantId),
    }),
  autopilot: (tenantId: RouteParam) =>
    enterpriseQueryOptions({
      queryKey: enterpriseKeys.autopilot(tenantId),
      queryFn: () => api.getAutopilotSettings(tenantId),
      enabled: Boolean(tenantId),
    }),
  autopilotDevices: (tenantId: RouteParam) =>
    enterpriseQueryOptions({
      queryKey: enterpriseKeys.autopilotDevices(tenantId),
      queryFn: () => api.listAutopilotDevices(tenantId),
      enabled: Boolean(tenantId),
    }),
  autopilotProfiles: (tenantId: RouteParam) =>
    enterpriseQueryOptions({
      queryKey: enterpriseKeys.autopilotProfiles(tenantId),
      queryFn: () => api.listAutopilotProfiles(tenantId),
      enabled: Boolean(tenantId),
    }),
  };
};
