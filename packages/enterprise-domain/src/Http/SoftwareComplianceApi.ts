import { Schema } from "effect";
import { HttpApi, HttpApiEndpoint, HttpApiGroup, HttpApiSchema } from "effect/http-api";
import {
  ApplicationComplianceResponse,
  ApplicationUsageReportRequest,
  ApplicationUsageReportResponse,
  LicensedSoftwareInput,
  SoftwareComplianceReportSchema,
} from "../softwareCompliance.js";
import {
  EnterpriseAuthRequiredErrors,
  EnterpriseBadRequest,
  EnterpriseNotFound,
  EnterpriseTenantReadErrors,
  EnterpriseTenantWriteErrors,
} from "../Errors.js";
import { TenantParam } from "./Params.js";

/** The licence record id is opaque to callers. */
const LicensedSoftwareParam = Schema.Struct({ tenantId: Schema.String, id: Schema.String });

/**
 * Application usage and licence compliance.
 *
 * Kept in its own group so the main dashboard client type stays below
 * TypeScript's declaration-size limit.
 */
export const softwareComplianceApi = HttpApiGroup.make("SoftwareComplianceApi")
  .add(
    HttpApiEndpoint.get("getSoftwareCompliance", "/v1/tenants/:tenantId/software-compliance", {
      error: EnterpriseTenantReadErrors,
      params: TenantParam,
      success: SoftwareComplianceReportSchema,
    }),
  )
  .add(
    HttpApiEndpoint.get(
      "getApplicationCompliance",
      "/v1/tenants/:tenantId/applications/:applicationId/compliance",
      {
        error: EnterpriseTenantReadErrors,
        params: Schema.Struct({ tenantId: Schema.String, applicationId: Schema.String }),
        success: ApplicationComplianceResponse,
      },
    ),
  )
  .add(
    HttpApiEndpoint.get(
      "exportSoftwareCompliance",
      "/v1/tenants/:tenantId/software-compliance/export",
      {
        error: EnterpriseTenantReadErrors,
        params: TenantParam,
        success: Schema.String.pipe(HttpApiSchema.asText()),
      },
    ),
  )
  .add(
    HttpApiEndpoint.post("createLicensedSoftware", "/v1/tenants/:tenantId/licensed-software", {
      error: EnterpriseTenantWriteErrors,
      params: TenantParam,
      payload: LicensedSoftwareInput,
      success: Schema.Struct({ id: Schema.String }),
    }),
  )
  .add(
    HttpApiEndpoint.patch(
      "patchLicensedSoftware",
      "/v1/tenants/:tenantId/licensed-software/:id",
      {
        error: [...EnterpriseTenantWriteErrors, EnterpriseNotFound.pipe(HttpApiSchema.status(404))],
        params: LicensedSoftwareParam,
        payload: LicensedSoftwareInput,
        success: Schema.Struct({ status: Schema.Literal("ok") }),
      },
    ),
  )
  .add(
    HttpApiEndpoint.delete(
      "deleteLicensedSoftware",
      "/v1/tenants/:tenantId/licensed-software/:id",
      {
        error: [...EnterpriseTenantWriteErrors, EnterpriseNotFound.pipe(HttpApiSchema.status(404))],
        params: LicensedSoftwareParam,
        success: Schema.Struct({ status: Schema.Literal("ok") }),
      },
    ),
  )
  .prefix("/api");

export const softwareComplianceHttpApi = HttpApi.make("MattraxSoftwareCompliance").add(
  softwareComplianceApi,
);

/**
 * Device-facing usage channel. The bearer token is the signed agent token from
 * the script channel, so a device can only report for itself.
 */
export const applicationUsageAgentApi = HttpApiGroup.make("ApplicationUsageAgentApi")
  .add(
    HttpApiEndpoint.post("reportApplicationUsage", "/v1/application-usage-agent/report", {
      error: [
        ...EnterpriseAuthRequiredErrors,
        EnterpriseBadRequest.pipe(HttpApiSchema.status(400)),
      ],
      payload: ApplicationUsageReportRequest,
      success: ApplicationUsageReportResponse,
    }),
  )
  .prefix("/api");
