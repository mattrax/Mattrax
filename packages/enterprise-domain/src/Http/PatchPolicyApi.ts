import { Schema } from "effect";
import { HttpApi, HttpApiEndpoint, HttpApiGroup } from "effect/http-api";
import {
  CreatePatchPolicyRequest,
  DevicePatchStatusResponse,
  PatchPatchPolicyRequest,
  PatchPolicyDetail,
  PatchPolicyListResponse,
  QueuePatchPolicyUpdatesRequest,
  QueuePatchPolicyUpdatesResult,
} from "../patchPolicy.js";
import {
  EnterpriseConditionalWriteErrors,
  EnterpriseStepUpRequired,
  EnterpriseTenantReadErrors,
  EnterpriseTenantWriteErrors,
} from "../Errors.js";
import { TenantDeviceParam, TenantParam, TenantPatchPolicyParam } from "./Params.js";

/**
 * Third-party patch management.
 *
 * A dedicated group keeps the generated client type for the main contract
 * within TypeScript's declaration-size limit, matching scripts, restricted
 * software and fleet migration.
 */
export const patchPolicyApi = HttpApiGroup.make("PatchPolicyApi")
  .add(
    HttpApiEndpoint.get("listPatchPolicies", "/v1/tenants/:tenantId/patch-policies", {
      error: EnterpriseTenantReadErrors,
      params: TenantParam,
      success: PatchPolicyListResponse,
    }),
  )
  .add(
    HttpApiEndpoint.post("createPatchPolicy", "/v1/tenants/:tenantId/patch-policies", {
      error: [...EnterpriseTenantWriteErrors, ...EnterpriseStepUpRequired],
      params: TenantParam,
      payload: CreatePatchPolicyRequest,
      success: Schema.Struct({ id: Schema.String }),
    }),
  )
  .add(
    HttpApiEndpoint.get("getPatchPolicy", "/v1/tenants/:tenantId/patch-policies/:id", {
      error: EnterpriseTenantReadErrors,
      params: TenantPatchPolicyParam,
      success: PatchPolicyDetail,
    }),
  )
  .add(
    HttpApiEndpoint.patch("patchPatchPolicy", "/v1/tenants/:tenantId/patch-policies/:id", {
      error: [...EnterpriseConditionalWriteErrors, ...EnterpriseStepUpRequired],
      params: TenantPatchPolicyParam,
      payload: PatchPatchPolicyRequest,
      success: Schema.Struct({ status: Schema.Literal("ok") }),
    }),
  )
  .add(
    HttpApiEndpoint.delete("deletePatchPolicy", "/v1/tenants/:tenantId/patch-policies/:id", {
      error: [...EnterpriseTenantWriteErrors, ...EnterpriseStepUpRequired],
      params: TenantPatchPolicyParam,
      success: Schema.Struct({ status: Schema.Literal("ok") }),
    }),
  )
  .add(
    HttpApiEndpoint.post(
      "queuePatchPolicyUpdates",
      "/v1/tenants/:tenantId/patch-policies/:id/queue",
      {
        error: [...EnterpriseTenantWriteErrors, ...EnterpriseStepUpRequired],
        params: TenantPatchPolicyParam,
        payload: QueuePatchPolicyUpdatesRequest,
        success: QueuePatchPolicyUpdatesResult,
      },
    ),
  )
  .add(
    HttpApiEndpoint.get(
      "getDevicePatchStatus",
      "/v1/tenants/:tenantId/devices/:id/patch-status",
      {
        error: EnterpriseTenantReadErrors,
        params: TenantDeviceParam,
        success: DevicePatchStatusResponse,
      },
    ),
  )
  .prefix("/api");

export const patchPolicyHttpApi = HttpApi.make("MattraxPatchPolicy").add(patchPolicyApi);
