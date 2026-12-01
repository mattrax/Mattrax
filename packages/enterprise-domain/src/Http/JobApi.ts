import { HttpApiEndpoint, HttpApiGroup, HttpApiSchema } from "effect/http-api";
import { Schema } from "effect";
import { TenantJobInfo, TenantJobListQuery, TenantJobListResponse } from "../Job.js";
import {
  EnterpriseBadRequest,
  EnterpriseNotFound,
  EnterpriseStepUpRequired,
  EnterpriseTenantExportErrors,
  EnterpriseTenantReadErrors,
} from "../Errors.js";
import { TenantJobParam, TenantParam } from "./Params.js";

/**
 * Durable tenant jobs. Start endpoints return a job id; these endpoints expose
 * progress, the terminal error and the finished artifact.
 */
export const enterpriseJobApi = HttpApiGroup.make("EnterpriseJob")
  .add(
    HttpApiEndpoint.get("listTenantJobs", "/v1/tenants/:tenantId/jobs", {
      error: EnterpriseTenantReadErrors,
      params: TenantParam,
      query: TenantJobListQuery,
      success: TenantJobListResponse,
    }),
  )
  .add(
    HttpApiEndpoint.get("getTenantJob", "/v1/tenants/:tenantId/jobs/:jobId", {
      error: [...EnterpriseTenantReadErrors, EnterpriseNotFound.pipe(HttpApiSchema.status(404))],
      params: TenantJobParam,
      success: TenantJobInfo,
    }),
  )
  .add(
    HttpApiEndpoint.get("downloadTenantJobArtifact", "/v1/tenants/:tenantId/jobs/:jobId/download", {
      error: [
        ...EnterpriseTenantExportErrors,
        ...EnterpriseStepUpRequired,
        EnterpriseNotFound.pipe(HttpApiSchema.status(404)),
        EnterpriseBadRequest.pipe(HttpApiSchema.status(400)),
      ],
      params: TenantJobParam,
      success: Schema.String.pipe(
        HttpApiSchema.asText({ contentType: "application/json; charset=utf-8" }),
      ),
    }),
  )
  .prefix("/api");
