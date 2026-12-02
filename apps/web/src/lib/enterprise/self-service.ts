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
  /** The first-class end-user portal, addressed by the published tenant slug. */
  getSelfServiceEntry: (tenantSlug: string) =>
    endpoint((api) =>
      api.getSelfServiceEntry({
        params: { tenantSlug },
      }),
    ),
  getSelfServiceEntryApproval: (tenantSlug: string, approvalId: string) =>
    endpoint((api) =>
      api.getSelfServiceEntryApproval({
        params: { tenantSlug, approvalId },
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
      { stepUp: "self-service-change" },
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
      // Publishing makes an executable action available to end users, so the
      // API takes the same step-up as a script edit.
      { stepUp: "script-change" },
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
  installSelfServiceEntryApplication: (tenantSlug: string, id: string, deviceId: string) =>
    endpoint((api) =>
      api.installSelfServiceEntryApplication({
        params: { tenantSlug, id: ApplicationId.fromParam(id) },
        payload: { deviceId: DeviceId.fromParam(deviceId) },
      }),
    ),
  runSelfServiceEntryScript: (tenantSlug: string, id: string, deviceId: string) =>
    endpoint((api) =>
      api.runSelfServiceEntryScript({
        params: { tenantSlug, id: ScriptId.fromParam(id) },
        payload: { deviceId: DeviceId.fromParam(deviceId) },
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
  selfServiceEntry: (tenantSlug: string, accountId?: string) =>
    enterpriseQueryOptions({
      // Keyed by account so a shared browser can never paint the previous
      // person's portal while the new session resolves.
      queryKey: enterpriseKeys.selfServiceEntry(tenantSlug, accountId),
      queryFn: () => api.getSelfServiceEntry(tenantSlug),
      enabled: Boolean(tenantSlug) && !isServer,
      gcTime: 0,
    }),
  selfServiceEntryApproval: (tenantSlug: string, approvalId: string) =>
    enterpriseQueryOptions({
      queryKey: enterpriseKeys.selfServiceEntryApproval(tenantSlug, approvalId),
      queryFn: () => api.getSelfServiceEntryApproval(tenantSlug, approvalId),
      enabled: Boolean(tenantSlug) && Boolean(approvalId) && !isServer,
    }),
  selfServiceAdmin: (tenantId: RouteParam) =>
    enterpriseQueryOptions({
      queryKey: enterpriseKeys.selfServiceAdmin(tenantId),
      queryFn: () => api.getSelfServiceAdmin(tenantId),
      enabled: Boolean(tenantId) && !isServer,
    }),
});
