import type {
  PatchSelfServiceItemRequest,
  PatchSelfServiceSettingsRequest,
} from "@mattrax/enterprise-domain/client";
import { ApplicationId, DeviceId, ScriptId } from "@mattrax/crypto";
import type { Enterprise } from "./clients";
import { enterpriseKeys } from "./keys";
import { enterpriseQueryOptions } from "./query-options";
import { required, endpoint } from "./transport";
import type { RouteParam } from "./transport";
import { isServer } from "@solidjs/web";

/** The tenant Self Service portal and its administrator configuration. */
export const createSelfServiceClient = () => ({
  getSelfServicePortal: (tenantId: RouteParam) =>
    endpoint((api) =>
      api.getSelfServicePortal({
        params: { tenantId: required(tenantId, "tenantId") },
      }),
    ),
  getSelfServiceAdmin: (tenantId: RouteParam) =>
    endpoint((api) =>
      api.getSelfServiceAdmin({
        params: { tenantId: required(tenantId, "tenantId") },
      }),
    ),
  patchSelfServiceSettings: (tenantId: RouteParam, payload: PatchSelfServiceSettingsRequest) =>
    endpoint((api) =>
      api.patchSelfServiceSettings({
        params: { tenantId: required(tenantId, "tenantId") },
        payload,
      }),
    ),
  patchSelfServiceApplication: (
    tenantId: RouteParam,
    id: RouteParam,
    payload: PatchSelfServiceItemRequest,
  ) =>
    endpoint((api) =>
      api.patchSelfServiceApplication({
        params: {
          tenantId: required(tenantId, "tenantId"),
          id: ApplicationId.fromParam(required(id, "id")),
        },
        payload,
      }),
    ),
  patchSelfServiceScript: (
    tenantId: RouteParam,
    id: RouteParam,
    payload: PatchSelfServiceItemRequest,
  ) =>
    endpoint((api) =>
      api.patchSelfServiceScript({
        params: {
          tenantId: required(tenantId, "tenantId"),
          id: ScriptId.fromParam(required(id, "id")),
        },
        payload,
      }),
    ),
  installSelfServiceApplication: (tenantId: RouteParam, id: RouteParam, deviceId: RouteParam) =>
    endpoint((api) =>
      api.installSelfServiceApplication({
        params: {
          tenantId: required(tenantId, "tenantId"),
          id: ApplicationId.fromParam(required(id, "id")),
        },
        payload: { deviceId: DeviceId.fromParam(required(deviceId, "deviceId")) },
      }),
    ),
  runSelfServiceScript: (tenantId: RouteParam, id: RouteParam, deviceId: RouteParam) =>
    endpoint((api) =>
      api.runSelfServiceScript({
        params: {
          tenantId: required(tenantId, "tenantId"),
          id: ScriptId.fromParam(required(id, "id")),
        },
        payload: { deviceId: DeviceId.fromParam(required(deviceId, "deviceId")) },
      }),
    ),
});

export const createSelfServiceQueries = (api: Enterprise) => ({
  selfServicePortal: (tenantId: RouteParam) =>
    enterpriseQueryOptions({
      queryKey: enterpriseKeys.selfServicePortal(tenantId),
      queryFn: () => api.getSelfServicePortal(tenantId),
      enabled: Boolean(tenantId) && !isServer,
    }),
  selfServiceAdmin: (tenantId: RouteParam) =>
    enterpriseQueryOptions({
      queryKey: enterpriseKeys.selfServiceAdmin(tenantId),
      queryFn: () => api.getSelfServiceAdmin(tenantId),
      enabled: Boolean(tenantId) && !isServer,
    }),
});
