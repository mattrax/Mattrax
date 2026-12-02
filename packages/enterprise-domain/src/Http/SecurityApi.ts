import { Schema } from "effect";
import { HttpApi, HttpApiEndpoint, HttpApiGroup, HttpApiSchema } from "effect/http-api";
import {
  CreateSecurityProviderRequest,
  CreateSecurityProviderResponse,
  DeviceSecurityResponse,
  PatchSecurityProviderRequest,
  PatchSecuritySettingsRequest,
  SECURITY_EVENT_ACTIONS,
  SECURITY_EVENT_SEVERITIES,
  SecurityAgentReportRequest,
  SecurityAgentReportResponse,
  SecurityEventListResponse,
  SecurityIngestRequest,
  SecurityIngestResponse,
  SecurityOverviewResponse,
  SecuritySettings,
} from "../endpointSecurity.js";
import {
  EnterpriseBadRequest,
  EnterpriseConflict,
  EnterpriseNotFound,
  EnterpriseStepUpRequired,
  EnterpriseTenantReadErrors,
  EnterpriseTenantWriteErrors,
  EnterpriseUnauthorized,
  EnterpriseAuthRequiredErrors,
} from "../Errors.js";
import { TenantDeviceParam, TenantParam, TenantSecurityProviderParam } from "./Params.js";

/**
 * Tenant configuration and fleet view for endpoint protection.
 *
 * Kept in its own `HttpApi` so the generated client type for the main
 * contract stays within TypeScript's declaration-size limit.
 */
export const securityApi = HttpApiGroup.make("SecurityApi")
  .add(
    HttpApiEndpoint.get("getSecurityOverview", "/v1/tenants/:tenantId/endpoint-security", {
      error: EnterpriseTenantReadErrors,
      params: TenantParam,
      success: SecurityOverviewResponse,
    }),
  )
  .add(
    HttpApiEndpoint.patch(
      "patchSecuritySettings",
      "/v1/tenants/:tenantId/endpoint-security/settings",
      {
        error: [...EnterpriseTenantWriteErrors, ...EnterpriseStepUpRequired],
        params: TenantParam,
        payload: PatchSecuritySettingsRequest,
        success: SecuritySettings,
      },
    ),
  )
  .add(
    HttpApiEndpoint.post(
      "createSecurityProvider",
      "/v1/tenants/:tenantId/endpoint-security/providers",
      {
        error: [...EnterpriseTenantWriteErrors, ...EnterpriseStepUpRequired],
        params: TenantParam,
        payload: CreateSecurityProviderRequest,
        success: CreateSecurityProviderResponse,
      },
    ),
  )
  .add(
    HttpApiEndpoint.patch(
      "patchSecurityProvider",
      "/v1/tenants/:tenantId/endpoint-security/providers/:providerId",
      {
        error: [...EnterpriseTenantWriteErrors, ...EnterpriseStepUpRequired, EnterpriseNotFound],
        params: TenantSecurityProviderParam,
        payload: PatchSecurityProviderRequest,
        success: Schema.Struct({ status: Schema.Literal("ok") }),
      },
    ),
  )
  .add(
    HttpApiEndpoint.delete(
      "deleteSecurityProvider",
      "/v1/tenants/:tenantId/endpoint-security/providers/:providerId",
      {
        error: [...EnterpriseTenantWriteErrors, ...EnterpriseStepUpRequired],
        params: TenantSecurityProviderParam,
        success: Schema.Struct({ status: Schema.Literal("ok") }),
      },
    ),
  )
  .add(
    HttpApiEndpoint.get("listSecurityEvents", "/v1/tenants/:tenantId/endpoint-security/events", {
      error: EnterpriseTenantReadErrors,
      params: TenantParam,
      query: Schema.Struct({
        severity: Schema.optional(Schema.Literals(SECURITY_EVENT_SEVERITIES)),
        action: Schema.optional(Schema.Literals(SECURITY_EVENT_ACTIONS)),
        deviceId: Schema.optional(Schema.String),
        limit: Schema.optional(Schema.Number),
      }),
      success: SecurityEventListResponse,
    }),
  )
  .add(
    HttpApiEndpoint.get(
      "getDeviceSecurity",
      "/v1/tenants/:tenantId/devices/:id/endpoint-security",
      {
        error: EnterpriseTenantReadErrors,
        params: TenantDeviceParam,
        success: DeviceSecurityResponse,
      },
    ),
  )
  .prefix("/api");

export const securityHttpApi = HttpApi.make("MattraxSecurity").add(securityApi);

/**
 * Device-facing channels. The agent proves its identity with the signed
 * device token; a provider proves it with the per-provider ingest token. No
 * dashboard session can call either endpoint.
 */
export const securityIngestApi = HttpApiGroup.make("SecurityIngestApi")
  .add(
    HttpApiEndpoint.post("reportSecurityAgent", "/v1/security-agent/report", {
      error: [
        ...EnterpriseAuthRequiredErrors,
        EnterpriseBadRequest.pipe(HttpApiSchema.status(400)),
        EnterpriseConflict.pipe(HttpApiSchema.status(409)),
      ],
      payload: SecurityAgentReportRequest,
      success: SecurityAgentReportResponse,
    }),
  )
  .add(
    HttpApiEndpoint.post("ingestSecurityWebhook", "/v1/security-webhook/report", {
      error: [
        ...EnterpriseAuthRequiredErrors,
        EnterpriseBadRequest.pipe(HttpApiSchema.status(400)),
        EnterpriseUnauthorized.pipe(HttpApiSchema.status(401)),
      ],
      payload: SecurityIngestRequest,
      success: SecurityIngestResponse,
    }),
  )
  .prefix("/api");
