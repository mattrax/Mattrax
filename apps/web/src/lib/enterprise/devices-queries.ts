import type { RouteParam } from "./transport";
import { enterpriseKeys } from "./keys";
import { enterpriseQueryOptions } from "./query-options";
import { infiniteQueryOptions } from "@tanstack/solid-query";
import type { InfiniteData } from "@tanstack/solid-query";
import { isServer } from "@solidjs/web";
import type { ApplicationInventoryQuery, DeviceActivityResponse } from "@mattrax/enterprise-domain/client";

import type { Enterprise } from "./clients";

/** Fleet devices, their views, actions, health, attributes and configuration. */
export const createDevicesQueries = (api: Enterprise) => {
  return {
  applicationInventory: (tenantId: RouteParam, query: ApplicationInventoryQuery = {}) =>
    enterpriseQueryOptions({
      queryKey: enterpriseKeys.applicationInventory(tenantId, query),
      queryFn: () => api.getApplicationInventory(tenantId, query),
      enabled: Boolean(tenantId) && !isServer,
    }),
  deviceApplications: (tenantId: RouteParam, id: RouteParam) =>
    enterpriseQueryOptions({
      queryKey: enterpriseKeys.deviceApplications(tenantId, id),
      queryFn: () => api.listDeviceApplications(tenantId, id),
      enabled: Boolean(tenantId && id) && !isServer,
    }),
  deviceRecoveryKey: (tenantId: RouteParam, id: RouteParam) =>
    enterpriseQueryOptions({
      queryKey: enterpriseKeys.deviceRecoveryKey(tenantId, id),
      queryFn: () => api.getDeviceRecoveryKey(tenantId, id),
      enabled: false,
    }),
  deviceHealth: (tenantId: RouteParam, id: RouteParam) =>
    enterpriseQueryOptions({
      queryKey: enterpriseKeys.deviceHealth(tenantId, id),
      queryFn: () => api.getDeviceHealth(tenantId, id),
      enabled: Boolean(tenantId && id),
    }),
  /** The overview's device, update and compliance banners share these two keys. */
  deviceHealthSummary: (tenantId: RouteParam) =>
    enterpriseQueryOptions({
      queryKey: enterpriseKeys.deviceHealthSummary(tenantId),
      queryFn: () => api.getDeviceHealthSummary(tenantId),
      enabled: Boolean(tenantId),
    }),
  deviceActivity: (tenantId: RouteParam, id: RouteParam, limit = 50) =>
    infiniteQueryOptions<
      DeviceActivityResponse,
      Error,
      InfiniteData<DeviceActivityResponse>,
      readonly unknown[],
      string | undefined
    >({
      queryKey: enterpriseKeys.deviceActivity(tenantId, id),
      queryFn: ({ pageParam }) =>
        api.getDeviceActivity(tenantId, id, { limit, cursor: pageParam }),
      initialPageParam: undefined,
      getNextPageParam: (lastPage) => (lastPage.hasMore ? lastPage.nextCursor : undefined),
      enabled: Boolean(tenantId && id) && !isServer,
    }),
  deviceCommands: (tenantId: RouteParam, id: RouteParam) =>
    enterpriseQueryOptions({
      queryKey: enterpriseKeys.deviceCommands(tenantId, id),
      queryFn: () => api.listDeviceCommands(tenantId, id),
      enabled: Boolean(tenantId && id),
    }),
  deviceWindowsSecurity: (tenantId: RouteParam, id: RouteParam) =>
    enterpriseQueryOptions({
      queryKey: enterpriseKeys.deviceWindowsSecurity(tenantId, id),
      queryFn: () => api.getDeviceWindowsSecurity(tenantId, id),
      enabled: Boolean(tenantId && id),
    }),
  deviceWindowsDiagnostics: (tenantId: RouteParam, id: RouteParam) =>
    enterpriseQueryOptions({
      queryKey: enterpriseKeys.deviceWindowsDiagnostics(tenantId, id),
      queryFn: () => api.listDeviceDiagnostics(tenantId, id),
      enabled: Boolean(tenantId && id),
    }),
  deviceAttributeCollection: (tenantId: RouteParam, id: RouteParam) =>
    enterpriseQueryOptions({
      queryKey: enterpriseKeys.deviceAttributeCollection(tenantId, id),
      queryFn: () => api.listDeviceAttributeCollection(tenantId, id),
      enabled: Boolean(tenantId && id),
    }),
  deviceEffectivePolicy: (tenantId: RouteParam, id: RouteParam) =>
    enterpriseQueryOptions({
      queryKey: enterpriseKeys.deviceEffectivePolicy(tenantId, id),
      queryFn: () => api.getDeviceEffectivePolicy(tenantId, id),
      enabled: Boolean(tenantId && id) && !isServer,
    }),
  deviceUsers: (tenantId: RouteParam, id: RouteParam) =>
    enterpriseQueryOptions({
      queryKey: enterpriseKeys.deviceUsers(tenantId, id),
      queryFn: () => api.getDeviceUsers(tenantId, id),
      enabled: Boolean(tenantId && id) && !isServer,
    }),
  deviceAppleUsers: (tenantId: RouteParam, id: RouteParam) =>
    enterpriseQueryOptions({
      queryKey: enterpriseKeys.deviceAppleUsers(tenantId, id),
      queryFn: () => api.listDeviceAppleUsers(tenantId, id),
      enabled: Boolean(tenantId && id) && !isServer,
    }),
  devicePreRegistrations: (tenantId: RouteParam) =>
    enterpriseQueryOptions({
      queryKey: enterpriseKeys.devicePreRegistrations(tenantId),
      queryFn: () => api.listDevicePreRegistrations(tenantId),
      enabled: Boolean(tenantId),
    }),
  devicePushHealth: (tenantId: RouteParam) =>
    enterpriseQueryOptions({
      queryKey: enterpriseKeys.devicePushHealth(tenantId),
      queryFn: () => api.getDevicePushHealth(tenantId),
      enabled: Boolean(tenantId),
    }),
  osPolicy: (tenantId: RouteParam) =>
    enterpriseQueryOptions({
      queryKey: enterpriseKeys.osPolicy(tenantId),
      queryFn: () => api.getTenantOsPolicy(tenantId),
      enabled: Boolean(tenantId),
    }),
  windowsUpdatePolicy: (tenantId: RouteParam) =>
    enterpriseQueryOptions({
      queryKey: enterpriseKeys.windowsUpdatePolicy(tenantId),
      queryFn: () => api.getWindowsUpdatePolicy(tenantId),
      enabled: Boolean(tenantId),
    }),
  osFleet: (tenantId: RouteParam) =>
    enterpriseQueryOptions({
      queryKey: enterpriseKeys.osFleet(tenantId),
      queryFn: () => api.getOsFleet(tenantId),
      enabled: Boolean(tenantId),
    }),
  windowsFailures: (tenantId: RouteParam, limit = 5) =>
    enterpriseQueryOptions({
      queryKey: enterpriseKeys.windowsFailures(tenantId),
      queryFn: () => api.listWindowsFailures(tenantId, { limit }),
      enabled: Boolean(tenantId),
    }),
  deviceWindowsFailures: (tenantId: RouteParam, deviceId: string | undefined, limit = 5) =>
    enterpriseQueryOptions({
      queryKey: enterpriseKeys.windowsFailures(tenantId, deviceId),
      queryFn: () => api.listWindowsFailures(tenantId, { deviceId, limit }),
      enabled: Boolean(tenantId) && Boolean(deviceId),
    }),
  };
};
