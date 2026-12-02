import { Schema } from "effect";
import { HttpApiEndpoint, HttpApiGroup } from "effect/http-api";
import {
  EnterpriseStepUpRequired,
  EnterpriseTenantReadErrors,
  EnterpriseTenantWriteErrors,
} from "../Errors.js";
import { EntraCompliancePreviewResponse } from "../entraCompliance.js";
import { EntraComplianceStatusResponse } from "../entraCompliance.js";
import { EntraComplianceSyncResult } from "../entraCompliance.js";
import { PatchEntraComplianceRequest } from "../entraCompliance.js";
import { EntraDirectorySyncResult } from "../Tenant.js";
import { EntraDirectorySyncStatus } from "../Tenant.js";
import { PatchEntraDirectorySyncRequest } from "../Tenant.js";
import { OkResponse } from "./EnterpriseApi.js";
import { TenantParam } from "./Params.js";
import { TenantDirectoryUserParam } from "./Params.js";

/**
 * Identity operations that do not fit in `EnterpriseApi`.
 *
 * That group is already at the size the declaration emitter can serialise, so
 * linking an SSO identity lives in its own group, like attributes, scripts and
 * dashboard queries.
 */
export const enterpriseIdentityApi = HttpApiGroup.make("EnterpriseIdentity")
  .add(
    HttpApiEndpoint.post(
      "linkDirectoryUserSso",
      "/v1/tenants/:tenantId/identity/directory/:id/sso-link",
      {
        error: [...EnterpriseTenantWriteErrors, ...EnterpriseStepUpRequired],
        params: TenantDirectoryUserParam,
        success: Schema.Struct({ status: Schema.Literal("ok") }),
      },
    ),
  )
  .add(
    HttpApiEndpoint.get("getEntraDirectorySync", "/v1/tenants/:tenantId/identity/directory", {
      error: EnterpriseTenantReadErrors,
      params: TenantParam,
      success: EntraDirectorySyncStatus,
    }),
  )
  .add(
    HttpApiEndpoint.patch("patchEntraDirectorySync", "/v1/tenants/:tenantId/identity/directory", {
      error: EnterpriseTenantWriteErrors,
      params: TenantParam,
      payload: PatchEntraDirectorySyncRequest,
      success: OkResponse,
    }),
  )
  .add(
    HttpApiEndpoint.post("syncEntraDirectory", "/v1/tenants/:tenantId/identity/directory/sync", {
      error: EnterpriseTenantWriteErrors,
      params: TenantParam,
      success: EntraDirectorySyncResult,
    }),
  )
  .add(
    HttpApiEndpoint.get("getEntraCompliance", "/v1/tenants/:tenantId/identity/compliance", {
      error: EnterpriseTenantReadErrors,
      params: TenantParam,
      success: EntraComplianceStatusResponse,
    }),
  )
  .add(
    HttpApiEndpoint.patch("patchEntraCompliance", "/v1/tenants/:tenantId/identity/compliance", {
      error: [...EnterpriseTenantWriteErrors, ...EnterpriseStepUpRequired],
      params: TenantParam,
      payload: PatchEntraComplianceRequest,
      success: EntraComplianceStatusResponse,
    }),
  )
  .add(
    HttpApiEndpoint.get(
      "previewEntraCompliance",
      "/v1/tenants/:tenantId/identity/compliance/preview",
      {
        error: EnterpriseTenantReadErrors,
        params: TenantParam,
        query: Schema.Struct({
          deviceId: Schema.optional(Schema.String),
          limit: Schema.optional(Schema.Number),
          offset: Schema.optional(Schema.Number),
        }),
        success: EntraCompliancePreviewResponse,
      },
    ),
  )
  .add(
    HttpApiEndpoint.post("syncEntraCompliance", "/v1/tenants/:tenantId/identity/compliance/sync", {
      error: [...EnterpriseTenantWriteErrors, ...EnterpriseStepUpRequired],
      params: TenantParam,
      success: EntraComplianceSyncResult,
    }),
  )
  .prefix("/api");
