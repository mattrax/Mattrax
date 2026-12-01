import { HttpApiEndpoint, HttpApiGroup } from "effect/http-api";
import { ApplicationInstallResult } from "../Application.js";
import { EnterpriseTenantReadErrors, EnterpriseTenantWriteErrors } from "../Errors.js";
import { RunScriptResponse } from "../scripts.js";
import {
  PatchSelfServiceItemRequest,
  PatchSelfServiceSettingsRequest,
  SelfServiceAdminResponse,
  SelfServiceInstallRequest,
  SelfServicePortalResponse,
} from "../SelfService.js";
import { TenantApplicationParam, TenantParam, TenantScriptParam } from "./Params.js";

/**
 * Tenant Self Service.
 *
 * A member-facing group kept separate from the administrator groups: its
 * responses are deliberately smaller, and its action endpoints are the only
 * place `self_service.use` authorises a device command. The portal still
 * reuses the ordinary install and script queues underneath.
 */
export const enterpriseSelfServiceApi = HttpApiGroup.make("EnterpriseSelfService")
  .add(
    HttpApiEndpoint.get("getSelfServicePortal", "/v1/tenants/:tenantId/self-service", {
      error: EnterpriseTenantReadErrors,
      params: TenantParam,
      success: SelfServicePortalResponse,
    }),
  )
  .add(
    HttpApiEndpoint.get("getSelfServiceAdmin", "/v1/tenants/:tenantId/self-service/settings", {
      error: EnterpriseTenantReadErrors,
      params: TenantParam,
      success: SelfServiceAdminResponse,
    }),
  )
  .add(
    HttpApiEndpoint.patch(
      "patchSelfServiceSettings",
      "/v1/tenants/:tenantId/self-service/settings",
      {
        error: EnterpriseTenantWriteErrors,
        params: TenantParam,
        payload: PatchSelfServiceSettingsRequest,
        success: SelfServiceAdminResponse,
      },
    ),
  )
  .add(
    HttpApiEndpoint.patch(
      "patchSelfServiceApplication",
      "/v1/tenants/:tenantId/self-service/applications/:id",
      {
        error: EnterpriseTenantWriteErrors,
        params: TenantApplicationParam,
        payload: PatchSelfServiceItemRequest,
        success: SelfServiceAdminResponse,
      },
    ),
  )
  .add(
    HttpApiEndpoint.patch(
      "patchSelfServiceScript",
      "/v1/tenants/:tenantId/self-service/scripts/:id",
      {
        error: EnterpriseTenantWriteErrors,
        params: TenantScriptParam,
        payload: PatchSelfServiceItemRequest,
        success: SelfServiceAdminResponse,
      },
    ),
  )
  .add(
    HttpApiEndpoint.post(
      "installSelfServiceApplication",
      "/v1/tenants/:tenantId/self-service/applications/:id/install",
      {
        error: EnterpriseTenantWriteErrors,
        params: TenantApplicationParam,
        payload: SelfServiceInstallRequest,
        success: ApplicationInstallResult,
      },
    ),
  )
  .add(
    HttpApiEndpoint.post(
      "runSelfServiceScript",
      "/v1/tenants/:tenantId/self-service/scripts/:id/run",
      {
        error: EnterpriseTenantWriteErrors,
        params: TenantScriptParam,
        payload: SelfServiceInstallRequest,
        success: RunScriptResponse,
      },
    ),
  )
  .prefix("/api");
