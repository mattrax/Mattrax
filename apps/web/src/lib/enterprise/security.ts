import { DeviceId, SecurityProviderId } from "@mattrax/crypto";
import type { RouteParam } from "./transport";
import { required, securityEndpoint } from "./transport";
import type {
  CreateSecurityProviderRequest,
  PatchSecurityProviderRequest,
  PatchSecuritySettingsRequest,
  SecurityEventAction,
  SecurityEventSeverity,
} from "@mattrax/enterprise-domain/client";

type SecurityEventQuery = {
  severity?: SecurityEventSeverity;
  action?: SecurityEventAction;
  deviceId?: string;
  limit?: number;
};

/** Endpoint protection: fleet overview, device card, detections and policy. */
export const createSecurityClient = () => ({
  getSecurityOverview: (tenantId: RouteParam) =>
    securityEndpoint((api) =>
      api.getSecurityOverview({ params: { tenantId: required(tenantId, "tenantId") } }),
    ),
  getDeviceSecurity: (tenantId: RouteParam, deviceId: RouteParam) =>
    securityEndpoint((api) =>
      api.getDeviceSecurity({
        params: {
          tenantId: required(tenantId, "tenantId"),
          id: DeviceId.fromParam(required(deviceId, "deviceId")),
        },
      }),
    ),
  listSecurityEvents: (tenantId: RouteParam, query: SecurityEventQuery = {}) =>
    securityEndpoint((api) =>
      api.listSecurityEvents({
        params: { tenantId: required(tenantId, "tenantId") },
        query,
      }),
    ),
  patchSecuritySettings: (tenantId: RouteParam, payload: PatchSecuritySettingsRequest) =>
    securityEndpoint(
      (api) =>
        api.patchSecuritySettings({
          params: { tenantId: required(tenantId, "tenantId") },
          payload,
        }),
      { stepUp: "security-settings" },
    ),
  createSecurityProvider: (tenantId: RouteParam, payload: CreateSecurityProviderRequest) =>
    securityEndpoint(
      (api) =>
        api.createSecurityProvider({
          params: { tenantId: required(tenantId, "tenantId") },
          payload,
        }),
      { stepUp: "security-provider-change" },
    ),
  patchSecurityProvider: (
    tenantId: RouteParam,
    providerId: RouteParam,
    payload: PatchSecurityProviderRequest,
  ) =>
    securityEndpoint(
      (api) =>
        api.patchSecurityProvider({
          params: {
            tenantId: required(tenantId, "tenantId"),
            providerId: SecurityProviderId.fromParam(required(providerId, "providerId")),
          },
          payload,
        }),
      { stepUp: "security-provider-change" },
    ),
  deleteSecurityProvider: (tenantId: RouteParam, providerId: RouteParam) =>
    securityEndpoint(
      (api) =>
        api.deleteSecurityProvider({
          params: {
            tenantId: required(tenantId, "tenantId"),
            providerId: SecurityProviderId.fromParam(required(providerId, "providerId")),
          },
        }),
      { stepUp: "security-provider-change" },
    ),
});
