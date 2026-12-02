import { HttpApiEndpoint, HttpApiGroup } from "effect/http-api";
import {
  ApplicationInstallResult,
  ApplicationListResponse,
  ApplicationNode,
  ApplicationUninstallResult,
  CreateApplicationRequest,
  SaveApplicationRequest,
} from "../Application.js";
import { ApplicationInventoryQuery, ApplicationInventoryResponse } from "../Device.js";
import { BulkOperationResult, IdResponse, IdsRequest } from "../Common.js";
import { LegacyListQuery } from "../Search.js";
import {
  EnterpriseApplicationErrors,
  EnterpriseConditionalWriteErrors,
  EnterpriseTenantReadErrors,
  EnterpriseTenantWriteErrors,
} from "../Errors.js";
import {
  DownloadPolicyApplicationResponse,
  EnterpriseApplicationDownloadErrors,
  EnterpriseApplicationUploadErrors,
  PolicyApplicationObject,
  UploadPolicyApplicationRequest,
} from "../Policy.js";
import {
  TenantApplicationDownloadParam,
  TenantApplicationInstallerDownloadParam,
  TenantApplicationInstallerParam,
  TenantApplicationParam,
  TenantParam,
} from "./Params.js";
import { OkResponse } from "./EnterpriseApi.js";

/**
 * Catalogue delivery actions kept out of `EnterpriseApi`.
 *
 * That group is already at the compiler's declaration-emit size limit; adding
 * another endpoint to it fails to serialise. These endpoints form a coherent
 * group of their own and share one generated client entry.
 */
export const enterpriseApplicationApi = HttpApiGroup.make("EnterpriseApplication")
  .add(
    HttpApiEndpoint.post("installApplication", "/v1/tenants/:tenantId/applications/:id/install", {
      error: EnterpriseTenantWriteErrors,
      params: TenantApplicationParam,
      success: ApplicationInstallResult,
    }),
  )
  .add(
    HttpApiEndpoint.post(
      "uninstallApplication",
      "/v1/tenants/:tenantId/applications/:id/uninstall",
      {
        error: EnterpriseTenantWriteErrors,
        params: TenantApplicationParam,
        success: ApplicationUninstallResult,
      },
    ),
  )
  .add(
    HttpApiEndpoint.post("uploadApplication", "/v1/tenants/:tenantId/applications/:id/upload", {
      error: EnterpriseApplicationUploadErrors,
      params: TenantApplicationParam,
      payload: UploadPolicyApplicationRequest,
      success: PolicyApplicationObject,
    }),
  )
  .add(
    HttpApiEndpoint.post(
      "uploadApplicationInstaller",
      "/v1/tenants/:tenantId/applications/:id/installers/:installerId/upload",
      {
        error: EnterpriseApplicationUploadErrors,
        params: TenantApplicationInstallerParam,
        payload: UploadPolicyApplicationRequest,
        success: PolicyApplicationObject,
      },
    ),
  )
  .add(
    HttpApiEndpoint.get(
      "downloadApplicationInstaller",
      "/v1/tenants/:tenantId/applications/:id/installers/:installerId/download/:sha256",
      {
        error: EnterpriseApplicationDownloadErrors,
        params: TenantApplicationInstallerDownloadParam,
        success: DownloadPolicyApplicationResponse,
      },
    ),
  )
  .add(
    HttpApiEndpoint.get(
      "downloadApplication",
      "/v1/tenants/:tenantId/applications/:id/download/:sha256",
      {
        error: EnterpriseApplicationDownloadErrors,
        params: TenantApplicationDownloadParam,
        success: DownloadPolicyApplicationResponse,
      },
    ),
  )
  .add(
    HttpApiEndpoint.get("listApplications", "/v1/tenants/:tenantId/applications", {
      error: EnterpriseTenantReadErrors,
      params: TenantParam,
      query: LegacyListQuery,
      success: ApplicationListResponse,
    }),
  )
  .add(
    HttpApiEndpoint.get("getApplicationInventory", "/v1/tenants/:tenantId/applications/inventory", {
      error: EnterpriseTenantReadErrors,
      params: TenantParam,
      query: ApplicationInventoryQuery,
      success: ApplicationInventoryResponse,
    }),
  )
  .add(
    HttpApiEndpoint.get("getApplication", "/v1/tenants/:tenantId/applications/:id", {
      error: EnterpriseTenantReadErrors,
      params: TenantApplicationParam,
      success: ApplicationNode,
    }),
  )
  .add(
    HttpApiEndpoint.post("createApplication", "/v1/tenants/:tenantId/applications", {
      error: EnterpriseApplicationErrors,
      params: TenantParam,
      payload: CreateApplicationRequest,
      success: IdResponse,
    }),
  )
  .add(
    HttpApiEndpoint.patch("saveApplication", "/v1/tenants/:tenantId/applications/:id", {
      error: EnterpriseConditionalWriteErrors,
      params: TenantApplicationParam,
      payload: SaveApplicationRequest,
      success: OkResponse,
    }),
  )
  .add(
    HttpApiEndpoint.delete("deleteApplications", "/v1/tenants/:tenantId/applications", {
      error: EnterpriseTenantWriteErrors,
      params: TenantParam,
      payload: IdsRequest,
      success: BulkOperationResult,
    }),
  )
  .prefix("/api");
