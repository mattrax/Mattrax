import { HttpApiEndpoint, HttpApiGroup } from "effect/http-api";
import { ApplicationInstallResult } from "../Application.js";
import { EnterpriseTenantReadErrors, EnterpriseTenantWriteErrors } from "../Errors.js";
import { RunScriptResponse } from "../scripts.js";
import {
  PatchSelfServiceItemRequest,
  PatchSelfServiceSettingsRequest,
  SelfServiceAdminResponse,
  SelfServiceEntryApproval,
  SelfServiceEntryResponse,
  SelfServiceInstallRequest,
  SelfServicePortalResponse,
} from "../SelfService.js";
import {
  TenantApplicationParam,
  TenantParam,
  TenantScriptParam,
  TenantSlugApplicationParam,
  TenantSlugApprovalParam,
  TenantSlugParam,
  TenantSlugScriptParam,
} from "./Params.js";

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


/**
 * The first-class end-user portal.
 *
 * Authenticated by the ordinary session (passkey or the tenant's Entra SSO)
 * but `tenantSlug`-scoped instead of member-scoped: the service resolves the
 * account to a directory person in that tenant and never requires membership.
 * The dashboard group above stays the administrator/member surface.
 *
 * Actions are deliberately separate endpoints rather than a permission bypass
 * on the administrator group: the service re-checks that the item is published,
 * assigned to the visitor's own device, and that the tenant switch is on.
 */
export const enterpriseSelfServiceEntryApi = HttpApiGroup.make("EnterpriseSelfServiceEntry")
  .add(
    HttpApiEndpoint.get("getSelfServiceEntry", "/v1/self-service/:tenantSlug", {
      error: EnterpriseTenantReadErrors,
      params: TenantSlugParam,
      success: SelfServiceEntryResponse,
    }),
  )
  .add(
    HttpApiEndpoint.get(
      "getSelfServiceEntryApproval",
      "/v1/self-service/:tenantSlug/approvals/:approvalId",
      {
        error: EnterpriseTenantReadErrors,
        params: TenantSlugApprovalParam,
        success: SelfServiceEntryApproval,
      },
    ),
  )
  .add(
    HttpApiEndpoint.post(
      "installSelfServiceEntryApplication",
      "/v1/self-service/:tenantSlug/applications/:id/install",
      {
        error: EnterpriseTenantWriteErrors,
        params: TenantSlugApplicationParam,
        payload: SelfServiceInstallRequest,
        success: ApplicationInstallResult,
      },
    ),
  )
  .add(
    HttpApiEndpoint.post(
      "runSelfServiceEntryScript",
      "/v1/self-service/:tenantSlug/scripts/:id/run",
      {
        error: EnterpriseTenantWriteErrors,
        params: TenantSlugScriptParam,
        payload: SelfServiceInstallRequest,
        success: RunScriptResponse,
      },
    ),
  )
  .prefix("/api");
