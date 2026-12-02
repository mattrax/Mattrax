import { CreateDashboardRequest } from "../dashboard.js";
import { CreateDashboardWidgetRequest } from "../dashboard.js";
import { CreateTenantRoleRequest } from "../rbac.js";
import { CreateWebhookEndpointRequest } from "../webhooks.js";
import { CreateWebhookEndpointResponse } from "../webhooks.js";
import { Dashboard } from "../dashboard.js";
import { DashboardLayoutRequest } from "../dashboard.js";
import { DashboardListResponse } from "../dashboard.js";
import { DashboardQueryRequest } from "../dashboard.js";
import { DashboardQueryResponse } from "../dashboard.js";
import { DashboardWidget } from "../dashboard.js";
import { HttpApiEndpoint } from "effect/http-api";
import { HttpApiGroup } from "effect/http-api";
import { HttpApiSchema } from "effect/http-api";
import { OpenApi } from "effect/http-api";
import { PatchDashboardRequest } from "../dashboard.js";
import { PatchDashboardWidgetRequest } from "../dashboard.js";
import { PatchTenantRoleRequest } from "../rbac.js";
import { PatchWebhookEndpointRequest } from "../webhooks.js";
import { RotateWebhookSecretResponse } from "../webhooks.js";
import { Schema } from "effect";
import { TenantRolesResponse } from "../rbac.js";
import { WebhookDeliveriesResponse } from "../webhooks.js";
import { WebhookDeliveryDetail } from "../webhooks.js";
import { WebhookDeliveryReplayResponse } from "../webhooks.js";
import { WebhookEndpointInfo } from "../webhooks.js";
import { WebhookEndpointsResponse } from "../webhooks.js";
import { WebhookTestResponse } from "../webhooks.js";
import { AbmAssignDeviceResponse } from "../Apple.js";
import { AbmDeviceInfo } from "../Apple.js";
import { AbmDevicesResponse } from "../Apple.js";
import { AbmProfileUrlResponse } from "../Apple.js";
import { AcceptInvitationRequest } from "../Account.js";
import { AcceptInvitationResponse } from "../Account.js";
import { ApnsCsrResponse } from "../Credential.js";
import { ApnsIdentityStatus } from "../Credential.js";
import { ApnsInfo } from "../Credential.js";
import { AppleBusinessManagerInfo } from "../Apple.js";
import { AppleBusinessManagerSyncResponse } from "../Apple.js";
import { AppleDeviceUsersResponse } from "../Device.js";
import { AppleEnrollmentProfileResponse } from "../Enrollment.js";
import { AppleFdeEscrowKeyInfo } from "../Device.js";
import { AppleUserActionRequest } from "../Device.js";
import { AppleUserActionResponse } from "../Device.js";
import { BindAppleUserIdentityRequest } from "../Device.js";
import { ApplicationStorefrontListResponse } from "../Application.js";
import { ApplicationStorefrontRefreshResult } from "../Application.js";
import { PatchApplicationStorefrontsRequest } from "../Application.js";
import { RefreshApplicationStorefrontsRequest } from "../Application.js";
import { UnlinkApplicationRequest } from "../Application.js";
import { UnlinkApplicationResult } from "../Application.js";
import { ApplicationInventoryQuery } from "../Device.js";
import { ApplicationInventoryResponse } from "../Device.js";
import { ApplicationListResponse } from "../Application.js";
import { ApplicationNode } from "../Application.js";
import { ApproveAccountRecoveryRequest } from "../Account.js";
import { AssignAutopilotProfileRequest } from "../Autopilot.js";
import { AuditExportQuery } from "../Audit.js";
import { AuditLogResponse } from "../Audit.js";
import { AuditSearchQuery } from "../Audit.js";
import { AuditSearchResponse } from "../Audit.js";
import { AutopilotDevicesResponse } from "../Autopilot.js";
import { AutopilotImportRequest } from "../Autopilot.js";
import { AutopilotImportResponse } from "../Autopilot.js";
import { AutopilotProfileInfo } from "../Autopilot.js";
import { AutopilotProfilesResponse } from "../Autopilot.js";
import { AutopilotSettingsResponse } from "../Autopilot.js";
import { AutopilotSyncResponse } from "../Autopilot.js";
import { BackupRunInfo } from "../Backup.js";
import { BillingCheckoutRequest } from "../Billing.js";
import { BillingCheckoutResponse } from "../Billing.js";
import { BillingInvoicesResponse } from "../Billing.js";
import { BillingPortalRequest } from "../Billing.js";
import { BillingPortalResponse } from "../Billing.js";
import { BillingSummary } from "../Tenant.js";
import { StorageUsageQuery, StorageUsageResponse } from "../storageUsage.js";
import { BulkOperationResult } from "../Common.js";
import { CreateApplicationRequest } from "../Application.js";
import { CreateAutopilotProfileRequest } from "../Autopilot.js";
import { CreateInvitationResponse } from "../Audit.js";
import { CreatePolicyRequest } from "../Policy.js";
import { CreateScimTokenResponse } from "../Scim.js";
import { CredentialHealthResponse } from "../Device.js";
import { DeviceActivationLockBypassCodeResponse } from "../Device.js";
import { DeviceActivityResponse } from "../Device.js";
import { DeviceApplicationsResponse } from "../Device.js";
import { DeviceCommandsResponse } from "../Device.js";
import { DeviceDeclarationsResponse } from "../Device.js";
import { DeviceHealthResponse } from "../Device.js";
import { DeviceHealthSummaryResponse } from "../Device.js";
import { DeviceIdentityRevokeResponse } from "../Device.js";
import { DeviceListResponse } from "../Search.js";
import { LegacyListQuery } from "../Search.js";
import { DeviceLocalAdminResponse } from "../Device.js";
import { DevicePreRegistrationImportRequest } from "../Search.js";
import { DevicePreRegistrationImportResponse } from "../Search.js";
import { DevicePreRegistrationListResponse } from "../Search.js";
import { DevicePushHealthResponse } from "../Device.js";
import { DeviceRecoveryKeyResponse } from "../Device.js";
import { DeviceRow } from "../Device.js";
import { DeviceSearchQuery } from "../Search.js";
import { DeviceSearchResponse } from "../Search.js";
import { DeviceUsersResponse } from "../Directory.js";
import { DirectoryResponse } from "../Directory.js";
import { DownloadPolicyApplicationResponse } from "../Policy.js";
import { DuplicateRequest } from "../Common.js";
import { EffectivePolicyResponse } from "../Policy.js";
import { EnrollmentAttemptsResponse } from "../Enrollment.js";
import { EnrollmentQuery } from "../Enrollment.js";
import { EnrollmentResponse } from "../Enrollment.js";
import { AppleByodConfigInfo } from "../Enrollment.js";
import { AppleByodTestResult } from "../Enrollment.js";
import { ConfirmAppleByodHardwareRequest } from "../Enrollment.js";
import { PatchAppleByodConfigRequest } from "../Enrollment.js";
import { TestAppleByodConfigRequest } from "../Enrollment.js";
import { AndroidEnterpriseInfo } from "../Android.js";
import { AndroidSignupResponse } from "../Android.js";
import { AndroidSyncResponse } from "../Android.js";
import { EnterpriseAndroidErrors } from "../Errors.js";
import { EnterpriseAndroidReadErrors } from "../Errors.js";
import { EnterpriseApnsErrors } from "../Errors.js";
import { EnterpriseApnsIdentityErrors } from "../Errors.js";
import { EnterpriseStepUpRequired } from "../Errors.js";
import { PatchTenantAndroidRequest } from "../Android.js";
import { EnterpriseAppleReadErrors } from "../Errors.js";
import { EnterpriseAppleWriteErrors } from "../Errors.js";
import { EnterpriseApplicationErrors } from "../Errors.js";
import { EnterpriseConditionalWriteErrors } from "../Errors.js";
import { EnterpriseAuthRequiredErrors } from "../Errors.js";
import { EnterpriseAutopilotReadErrors } from "../Errors.js";
import { EnterpriseAutopilotWriteErrors } from "../Errors.js";
import { EnterpriseBackupWriteErrors } from "../Errors.js";
import { EnterpriseBadRequest } from "../Errors.js";
import { EnterpriseBillingPortalErrors } from "../Errors.js";
import { EnterpriseBillingReadErrors } from "../Errors.js";
import { EnterpriseConflict } from "../Errors.js";
import { EnterpriseDbErrors } from "../Errors.js";
import { EnterpriseForbidden } from "../Errors.js";
import { EnterpriseNoDomainErrors } from "../Errors.js";
import { EnterpriseNotFound } from "../Errors.js";
import { EnterprisePolicyApplicationDownloadErrors } from "../Errors.js";
import { EnterprisePolicyApplicationUploadErrors } from "../Errors.js";
import { EnterprisePublicAdeProfileErrors } from "../Errors.js";
import { EnterprisePublicEnrollmentProfileErrors } from "../Errors.js";
import { EnterprisePublicNotFoundErrors } from "../Errors.js";
import { EnterpriseSsoErrors } from "../Errors.js";
import { EnterpriseTenantImportErrors } from "../Errors.js";
import { EnterpriseTenantReadErrors } from "../Errors.js";
import { EnterpriseTenantAccountRemoveErrors } from "../Errors.js";
import { EnterpriseTenantValidatedReadErrors } from "../Errors.js";
import { EnterpriseTenantWriteErrors } from "../Errors.js";
import { EntraDirectorySyncResult } from "../Tenant.js";
import { EntraDirectorySyncStatus } from "../Tenant.js";
import { EntraDomainsResponse } from "../Tenant.js";
import { GoogleDirectoryCredentialsRequest } from "../Tenant.js";
import { GoogleDirectorySyncResult } from "../Tenant.js";
import { GoogleDirectorySyncStatus } from "../Tenant.js";
import { IdParam } from "./Params.js";
import { ImportTenantScepCaRequest } from "../Enrollment.js";
import { InvitationOptionsResponse } from "../Tenant.js";
import { InvitationPreviewQuery } from "../Tenant.js";
import { InvitationPreviewResponse } from "../Tenant.js";
import { InviteTenantAccountRequest } from "../Tenant.js";
import { ListTenantInvitationsQuery } from "../Tenant.js";
import { AcceptTenantOwnershipTransferRequest } from "../Tenant.js";
import { AcceptTenantOwnershipTransferResponse } from "../Tenant.js";
import { OwnershipTransferPreviewQuery } from "../Tenant.js";
import { OwnershipTransferPreviewResponse } from "../Tenant.js";
import { RequestTenantOwnershipTransferRequest } from "../Tenant.js";
import { RequestTenantOwnershipTransferResponse } from "../Tenant.js";
import { TenantOwnershipTransferResponse } from "../Tenant.js";

import { SaveApplicationRequest } from "../Application.js";
import { PatchDeviceRequest } from "../Device.js";
import { PatchEntraDirectorySyncRequest } from "../Tenant.js";
import { PatchGoogleDirectorySyncRequest } from "../Tenant.js";
import { PatchPolicyRequest } from "../Policy.js";
import { PatchSsoConfigRequest } from "../Tenant.js";
import { PolicyApplicationObject } from "../Policy.js";
import { PolicyDeploymentsResponse } from "../Common.js";
import { PolicyListResponse } from "../Search.js";
import { PolicyRow } from "../Policy.js";
import { ResendTenantInvitationResponse } from "../Tenant.js";
import { ScimTokensResponse } from "../Scim.js";
import { SearchResult } from "../Directory.js";
import { SetDeviceUsersRequest } from "../Directory.js";
import { SsoConfigResponse } from "../Tenant.js";
import { TenantAdamIdParam } from "./Params.js";
import { TenantAutopilotDeviceParam } from "./Params.js";
import { TenantAutopilotProfileParam } from "./Params.js";
import { TenantBackupsResponse } from "../Backup.js";
import { TenantDashboardParam } from "./Params.js";
import { TenantDeploymentParam } from "./Params.js";
import { TenantDashboardWidgetParam } from "./Params.js";
import { TenantDetail } from "../Tenant.js";
import { TenantDeviceUserParam } from "./Params.js";
import { TenantEnrollmentInfo } from "../Enrollment.js";
import { TenantApplicationParam } from "./Params.js";
import { TenantBackupParam } from "./Params.js";
import { TenantDeviceParam } from "./Params.js";
import { TenantPolicyParam } from "./Params.js";
import { TenantImportRequest } from "../Backup.js";
import { TenantImportResponse } from "../Backup.js";
import { TenantInvitationParam } from "./Params.js";
import { TenantInvitationsResponse } from "../Tenant.js";
import { TenantAccountParam } from "./Params.js";
import { TenantParam } from "./Params.js";
import { TenantPolicyApplicationParam } from "./Params.js";
import { TenantPreRegistrationParam } from "./Params.js";
import { TenantRoleParam } from "./Params.js";
import { TenantScepCaInfo } from "../Enrollment.js";
import { TenantSerialParam } from "./Params.js";
import { TenantTokenParam } from "./Params.js";
import { TenantSecuritySettings } from "../Account.js";
import { TenantWebhookDeliveryParam } from "./Params.js";
import { TenantWebhookParam } from "./Params.js";
import { UpdateAutopilotProfileRequest } from "../Autopilot.js";
import { UpdateTenantSecurityRequest } from "../Account.js";
import { UploadApnsRequest } from "../Credential.js";
import { UploadAppleBusinessManagerTokenRequest } from "../Apple.js";
import { UploadAppleFdeEscrowKeyRequest } from "../Device.js";
import { UploadPolicyApplicationRequest } from "../Policy.js";
import { UploadVppTokenRequest } from "../Apple.js";
import { VppAssetsResponse } from "../Apple.js";
import { VppInfo } from "../Apple.js";
import { VppInstallRequest } from "../Apple.js";
import { VppInstallResponse } from "../Apple.js";
import { VppReleaseRequest } from "../Apple.js";
import { VppReleaseResponse } from "../Apple.js";
import { VppSyncResponse } from "../Apple.js";
import { WebhookDeliveryQuery } from "../Common.js";
import { CreateScimTokenRequest } from "../Scim.js";
import { CreateTenantRequest } from "../Tenant.js";
import { IdResponse } from "../Common.js";
import { IdsRequest } from "../Common.js";

import { PatchPolicyAssignmentsRequest } from "../Policy.js";
import { PatchTenantEnrollmentRequest } from "../Enrollment.js";
import { PatchTenantRequest } from "../Tenant.js";
import { PatchTenantAccountRequest } from "../Tenant.js";
import { PolicyAssignmentsResponse } from "../Policy.js";
import { TenantListResponse } from "../Tenant.js";
import { TenantAccountsResponse } from "../Tenant.js";
import { VppAssignmentsResponse } from "../Apple.js";

/**
 * The response every mutating endpoint returns when there is nothing to say.
 *
 * Declared once so the generated client type references one schema instead of
 * one per endpoint: this group is large enough that individual copies push
 * declaration emit past the compiler's size limit.
 */
export const OkResponse = Schema.Struct({ status: Schema.Literal("ok") });

// Each endpoint is declared once and referenced by name. Inlining every
// endpoint into one chain makes the group's inferred type exceed TypeScript's
// declaration-serialisation limit; naming them keeps the emitted declaration
// small while preserving the exact endpoint types.
const enterpriseApiEndpoint1 =
  HttpApiEndpoint.get("listTenants", "/v1/tenants", {
      error: [...EnterpriseAuthRequiredErrors, EnterpriseForbidden.pipe(HttpApiSchema.status(403))],
      success: TenantListResponse,
    });

const enterpriseApiEndpoint2 =
  HttpApiEndpoint.post("createTenant", "/v1/tenants", {
      error: [
        ...EnterpriseAuthRequiredErrors,
        ...EnterpriseDbErrors,
        EnterpriseBadRequest.pipe(HttpApiSchema.status(400)),
        EnterpriseForbidden.pipe(HttpApiSchema.status(403)),
      ],
      payload: CreateTenantRequest,
      success: IdResponse,
    });

const enterpriseApiEndpoint3 =
  HttpApiEndpoint.get("getTenant", "/v1/tenants/:tenantId", {
      error: EnterpriseTenantReadErrors,
      params: TenantParam,
      success: TenantDetail,
    });

const enterpriseApiEndpoint4 =
  HttpApiEndpoint.post("importTenant", "/v1/tenants/import", {
      error: EnterpriseTenantImportErrors,
      payload: TenantImportRequest,
      success: TenantImportResponse,
    });

const enterpriseApiEndpoint5 =
  HttpApiEndpoint.post("runTenantBackup", "/v1/tenants/:tenantId/backups", {
      error: EnterpriseTenantWriteErrors,
      params: TenantParam,
      success: BackupRunInfo,
    });

const enterpriseApiEndpoint6 =
  HttpApiEndpoint.get("listTenantBackups", "/v1/tenants/:tenantId/backups", {
      error: EnterpriseTenantReadErrors,
      params: TenantParam,
      success: TenantBackupsResponse,
    });

const enterpriseApiEndpoint7 =
  HttpApiEndpoint.post("pinTenantBackup", "/v1/tenants/:tenantId/backups/:id/pin", {
      error: [...EnterpriseBackupWriteErrors, ...EnterpriseStepUpRequired],
      params: TenantBackupParam,
      success: BackupRunInfo,
    });

const enterpriseApiEndpoint8 =
  HttpApiEndpoint.post("unpinTenantBackup", "/v1/tenants/:tenantId/backups/:id/unpin", {
      error: [...EnterpriseBackupWriteErrors, ...EnterpriseStepUpRequired],
      params: TenantBackupParam,
      success: BackupRunInfo,
    });

const enterpriseApiEndpoint9 =
  HttpApiEndpoint.delete("deleteTenantBackup", "/v1/tenants/:tenantId/backups/:id", {
      error: [...EnterpriseBackupWriteErrors, ...EnterpriseStepUpRequired],
      params: TenantBackupParam,
      success: OkResponse,
    });

const enterpriseApiEndpoint10 =
  HttpApiEndpoint.patch("patchTenant", "/v1/tenants/:tenantId", {
      error: EnterpriseTenantWriteErrors,
      params: TenantParam,
      payload: PatchTenantRequest,
      success: OkResponse,
    });

const enterpriseApiEndpoint11 =
  HttpApiEndpoint.get("getTenantSecurity", "/v1/tenants/:tenantId/security", {
      error: EnterpriseTenantReadErrors,
      params: TenantParam,
      success: TenantSecuritySettings,
    });

const enterpriseApiEndpoint12 =
  HttpApiEndpoint.patch("patchTenantSecurity", "/v1/tenants/:tenantId/security", {
      error: [...EnterpriseTenantWriteErrors, ...EnterpriseStepUpRequired],
      params: TenantParam,
      payload: UpdateTenantSecurityRequest,
      success: TenantSecuritySettings,
    });

const enterpriseApiEndpoint13 =
  HttpApiEndpoint.post("approveAccountRecovery", "/v1/tenants/:tenantId/recovery/approve", {
      error: [...EnterpriseTenantWriteErrors, ...EnterpriseStepUpRequired],
      params: TenantParam,
      payload: ApproveAccountRecoveryRequest,
      success: OkResponse,
    });

const enterpriseApiEndpoint14 =
  HttpApiEndpoint.get("getSsoConfig", "/v1/tenants/:tenantId/sso", {
      error: EnterpriseTenantWriteErrors,
      params: TenantParam,
      success: SsoConfigResponse,
    });

const enterpriseApiEndpoint15 =
  HttpApiEndpoint.patch("patchSsoConfig", "/v1/tenants/:tenantId/sso", {
      error: [...EnterpriseSsoErrors, ...EnterpriseStepUpRequired],
      params: TenantParam,
      payload: PatchSsoConfigRequest,
      success: SsoConfigResponse,
    });

const enterpriseApiEndpoint16 =
  HttpApiEndpoint.get("getEntraDirectorySync", "/v1/tenants/:tenantId/identity/directory", {
      error: EnterpriseTenantReadErrors,
      params: TenantParam,
      success: EntraDirectorySyncStatus,
    });

const enterpriseApiEndpoint17 =
  HttpApiEndpoint.patch("patchEntraDirectorySync", "/v1/tenants/:tenantId/identity/directory", {
      error: EnterpriseTenantWriteErrors,
      params: TenantParam,
      payload: PatchEntraDirectorySyncRequest,
      success: OkResponse,
    });

const enterpriseApiEndpoint18 =
  HttpApiEndpoint.post("syncEntraDirectory", "/v1/tenants/:tenantId/identity/directory/sync", {
      error: EnterpriseTenantWriteErrors,
      params: TenantParam,
      success: EntraDirectorySyncResult,
    });

const enterpriseApiEndpoint19 =
  HttpApiEndpoint.get(
      "getGoogleDirectorySync",
      "/v1/tenants/:tenantId/identity/directory/google",
      {
        error: EnterpriseTenantReadErrors,
        params: TenantParam,
        success: GoogleDirectorySyncStatus,
      },
    );

const enterpriseApiEndpoint20 =
  HttpApiEndpoint.patch(
      "patchGoogleDirectorySync",
      "/v1/tenants/:tenantId/identity/directory/google",
      {
        error: EnterpriseTenantWriteErrors,
        params: TenantParam,
        payload: PatchGoogleDirectorySyncRequest,
        success: OkResponse,
      },
    );

const enterpriseApiEndpoint21 =
  HttpApiEndpoint.put(
      "putGoogleDirectoryCredentials",
      "/v1/tenants/:tenantId/identity/directory/google/credentials",
      {
        error: [...EnterpriseSsoErrors, ...EnterpriseStepUpRequired],
        params: TenantParam,
        payload: GoogleDirectoryCredentialsRequest,
        success: GoogleDirectorySyncStatus,
      },
    );

const enterpriseApiEndpoint22 =
  HttpApiEndpoint.delete(
      "deleteGoogleDirectoryCredentials",
      "/v1/tenants/:tenantId/identity/directory/google/credentials",
      {
        error: [...EnterpriseSsoErrors, ...EnterpriseStepUpRequired],
        params: TenantParam,
        success: GoogleDirectorySyncStatus,
      },
    );

const enterpriseApiEndpoint23 =
  HttpApiEndpoint.post(
      "syncGoogleDirectory",
      "/v1/tenants/:tenantId/identity/directory/google/sync",
      {
        error: EnterpriseTenantWriteErrors,
        params: TenantParam,
        success: GoogleDirectorySyncResult,
      },
    );

const enterpriseApiEndpoint24 =
  HttpApiEndpoint.get("listEntraDomains", "/v1/tenants/:tenantId/identity/domains", {
      error: EnterpriseTenantReadErrors,
      params: TenantParam,
      success: EntraDomainsResponse,
    });

const enterpriseApiEndpoint25 =
  HttpApiEndpoint.post("refreshEntraDomains", "/v1/tenants/:tenantId/identity/domains/refresh", {
      error: EnterpriseTenantWriteErrors,
      params: TenantParam,
      success: EntraDomainsResponse,
    });

const enterpriseApiEndpoint26 =
  HttpApiEndpoint.get("getAutopilotSettings", "/v1/tenants/:tenantId/autopilot", {
      error: EnterpriseAutopilotReadErrors,
      params: TenantParam,
      success: AutopilotSettingsResponse,
    });

const enterpriseApiEndpoint27 =
  HttpApiEndpoint.get("listAutopilotDevices", "/v1/tenants/:tenantId/autopilot/devices", {
      error: EnterpriseAutopilotReadErrors,
      params: TenantParam,
      success: AutopilotDevicesResponse,
    });

const enterpriseApiEndpoint28 =
  HttpApiEndpoint.post("importAutopilotDevices", "/v1/tenants/:tenantId/autopilot/import", {
      error: EnterpriseAutopilotWriteErrors,
      params: TenantParam,
      payload: AutopilotImportRequest,
      success: AutopilotImportResponse,
    });

const enterpriseApiEndpoint29 =
  HttpApiEndpoint.post("syncAutopilotDevices", "/v1/tenants/:tenantId/autopilot/sync", {
      error: EnterpriseAutopilotWriteErrors,
      params: TenantParam,
      success: AutopilotSyncResponse,
    });

const enterpriseApiEndpoint30 =
  HttpApiEndpoint.delete(
      "deleteAutopilotDevice",
      "/v1/tenants/:tenantId/autopilot/devices/:serial",
      {
        error: EnterpriseAutopilotWriteErrors,
        params: TenantAutopilotDeviceParam,
        success: OkResponse,
      },
    );

const enterpriseApiEndpoint31 =
  HttpApiEndpoint.get("listAutopilotProfiles", "/v1/tenants/:tenantId/autopilot/profiles", {
      error: EnterpriseAutopilotReadErrors,
      params: TenantParam,
      success: AutopilotProfilesResponse,
    });

const enterpriseApiEndpoint32 =
  HttpApiEndpoint.post("createAutopilotProfile", "/v1/tenants/:tenantId/autopilot/profiles", {
      error: EnterpriseAutopilotWriteErrors,
      params: TenantParam,
      payload: CreateAutopilotProfileRequest,
      success: AutopilotProfileInfo,
    });

const enterpriseApiEndpoint33 =
  HttpApiEndpoint.patch(
      "updateAutopilotProfile",
      "/v1/tenants/:tenantId/autopilot/profiles/:profileId",
      {
        error: EnterpriseAutopilotWriteErrors,
        params: TenantAutopilotProfileParam,
        payload: UpdateAutopilotProfileRequest,
        success: AutopilotProfileInfo,
      },
    );

const enterpriseApiEndpoint34 =
  HttpApiEndpoint.post(
      "assignAutopilotProfile",
      "/v1/tenants/:tenantId/autopilot/profiles/:profileId/assign",
      {
        error: EnterpriseAutopilotWriteErrors,
        params: TenantAutopilotProfileParam,
        payload: AssignAutopilotProfileRequest,
        success: AutopilotProfileInfo,
      },
    );

const enterpriseApiEndpoint35 =
  HttpApiEndpoint.get("listScimTokens", "/v1/tenants/:tenantId/scim-tokens", {
      error: EnterpriseTenantWriteErrors,
      params: TenantParam,
      success: ScimTokensResponse,
    });

const enterpriseApiEndpoint36 =
  HttpApiEndpoint.post("createScimToken", "/v1/tenants/:tenantId/scim-tokens", {
      error: [...EnterpriseTenantWriteErrors, ...EnterpriseStepUpRequired],
      params: TenantParam,
      payload: CreateScimTokenRequest,
      success: CreateScimTokenResponse,
    });

const enterpriseApiEndpoint37 =
  HttpApiEndpoint.delete("revokeScimToken", "/v1/tenants/:tenantId/scim-tokens/:tokenId", {
      error: EnterpriseTenantWriteErrors,
      params: TenantTokenParam,
      success: OkResponse,
    });

const enterpriseApiEndpoint38 =
  HttpApiEndpoint.get("listAuditLog", "/v1/tenants/:tenantId/audit-log", {
      error: EnterpriseTenantReadErrors,
      params: TenantParam,
      success: AuditLogResponse,
    });

const enterpriseApiEndpoint39 =
  HttpApiEndpoint.get("searchAuditLog", "/v1/tenants/:tenantId/audit/search", {
      error: EnterpriseTenantValidatedReadErrors,
      params: TenantParam,
      query: AuditSearchQuery,
      success: AuditSearchResponse,
    });

const enterpriseApiEndpoint40 =
  HttpApiEndpoint.get("exportAuditLog", "/v1/tenants/:tenantId/audit/export", {
      error: EnterpriseTenantValidatedReadErrors,
      params: TenantParam,
      query: AuditExportQuery,
      success: Schema.String.pipe(HttpApiSchema.asText({ contentType: "text/csv; charset=utf-8" })),
    });

const enterpriseApiEndpoint41 =
  HttpApiEndpoint.get("listWebhookEndpoints", "/v1/tenants/:tenantId/webhooks", {
      // Listing reveals delivery health, so it is limited to owner/admin just
      // like the mutations.
      error: EnterpriseTenantWriteErrors,
      params: TenantParam,
      success: WebhookEndpointsResponse,
    });

const enterpriseApiEndpoint42 =
  HttpApiEndpoint.post("createWebhookEndpoint", "/v1/tenants/:tenantId/webhooks", {
      error: EnterpriseTenantWriteErrors,
      params: TenantParam,
      payload: CreateWebhookEndpointRequest,
      success: CreateWebhookEndpointResponse,
    });

const enterpriseApiEndpoint43 =
  HttpApiEndpoint.patch("patchWebhookEndpoint", "/v1/tenants/:tenantId/webhooks/:webhookId", {
      error: EnterpriseTenantWriteErrors,
      params: TenantWebhookParam,
      payload: PatchWebhookEndpointRequest,
      success: WebhookEndpointInfo,
    });

const enterpriseApiEndpoint44 =
  HttpApiEndpoint.delete("deleteWebhookEndpoint", "/v1/tenants/:tenantId/webhooks/:webhookId", {
      error: EnterpriseTenantWriteErrors,
      params: TenantWebhookParam,
      success: OkResponse,
    });

const enterpriseApiEndpoint45 =
  HttpApiEndpoint.post(
      "rotateWebhookSecret",
      "/v1/tenants/:tenantId/webhooks/:webhookId/rotate-secret",
      {
        error: EnterpriseTenantWriteErrors,
        params: TenantWebhookParam,
        success: RotateWebhookSecretResponse,
      },
    );

const enterpriseApiEndpoint46 =
  HttpApiEndpoint.post("testWebhookEndpoint", "/v1/tenants/:tenantId/webhooks/:webhookId/test", {
      error: EnterpriseTenantWriteErrors,
      params: TenantWebhookParam,
      success: WebhookTestResponse,
    });

const enterpriseApiEndpoint47 =
  HttpApiEndpoint.get(
      "listWebhookDeliveries",
      "/v1/tenants/:tenantId/webhooks/:webhookId/deliveries",
      {
        // Delivery history is read-gated (`webhooks.read`); the handler relies
        // on the method→permission mapping rather than tenant write.
        error: EnterpriseTenantValidatedReadErrors,
        params: TenantWebhookParam,
        query: WebhookDeliveryQuery,
        success: WebhookDeliveriesResponse,
      },
    );

const enterpriseApiEndpoint48 =
  HttpApiEndpoint.get(
      "getWebhookDelivery",
      "/v1/tenants/:tenantId/webhooks/:webhookId/deliveries/:deliveryId",
      {
        error: EnterpriseTenantValidatedReadErrors,
        params: TenantWebhookDeliveryParam,
        success: WebhookDeliveryDetail,
      },
    );

const enterpriseApiEndpoint49 =
  HttpApiEndpoint.post(
      "replayWebhookDelivery",
      "/v1/tenants/:tenantId/webhooks/:webhookId/deliveries/:deliveryId/replay",
      {
        error: EnterpriseTenantWriteErrors,
        params: TenantWebhookDeliveryParam,
        success: WebhookDeliveryReplayResponse,
      },
    );

const enterpriseApiEndpoint50 =
  HttpApiEndpoint.get("listTenantAccounts", "/v1/tenants/:tenantId/accounts", {
      error: EnterpriseTenantReadErrors,
      params: TenantParam,
      success: TenantAccountsResponse,
    });

const enterpriseApiEndpoint51 =
  HttpApiEndpoint.get("listTenantRoles", "/v1/tenants/:tenantId/roles", {
      error: EnterpriseTenantReadErrors,
      params: TenantParam,
      success: TenantRolesResponse,
    });

const enterpriseApiEndpoint52 =
  HttpApiEndpoint.post("createTenantRole", "/v1/tenants/:tenantId/roles", {
      error: EnterpriseTenantWriteErrors,
      params: TenantParam,
      payload: CreateTenantRoleRequest,
      success: Schema.Struct({ id: Schema.String }),
    });

const enterpriseApiEndpoint53 =
  HttpApiEndpoint.patch("patchTenantRole", "/v1/tenants/:tenantId/roles/:roleId", {
      error: EnterpriseTenantWriteErrors,
      params: TenantRoleParam,
      payload: PatchTenantRoleRequest,
      success: OkResponse,
    });

const enterpriseApiEndpoint54 =
  HttpApiEndpoint.delete("deleteTenantRole", "/v1/tenants/:tenantId/roles/:roleId", {
      error: EnterpriseTenantWriteErrors,
      params: TenantRoleParam,
      success: OkResponse,
    });

const enterpriseApiEndpoint55 =
  HttpApiEndpoint.post("inviteTenantAccount", "/v1/tenants/:tenantId/invitations", {
      error: EnterpriseTenantWriteErrors,
      params: TenantParam,
      payload: InviteTenantAccountRequest,
      success: CreateInvitationResponse,
    });

const enterpriseApiEndpoint56 =
  HttpApiEndpoint.post("acceptInvitation", "/v1/invitations/accept", {
      error: [
        ...EnterpriseAuthRequiredErrors,
        ...EnterpriseDbErrors,
        EnterpriseBadRequest.pipe(HttpApiSchema.status(400)),
        EnterpriseNotFound.pipe(HttpApiSchema.status(404)),
        EnterpriseForbidden.pipe(HttpApiSchema.status(403)),
        EnterpriseConflict.pipe(HttpApiSchema.status(409)),
      ],
      payload: AcceptInvitationRequest,
      success: AcceptInvitationResponse,
    });

const enterpriseApiEndpoint57 =
  HttpApiEndpoint.get("previewInvitation", "/v1/invitations/preview", {
      error: EnterpriseNoDomainErrors,
      query: InvitationPreviewQuery,
      success: InvitationPreviewResponse,
    });

const enterpriseApiEndpoint58 =
  HttpApiEndpoint.get("listTenantInvitations", "/v1/tenants/:tenantId/invitations", {
      error: EnterpriseTenantValidatedReadErrors,
      params: TenantParam,
      query: ListTenantInvitationsQuery,
      success: TenantInvitationsResponse,
    });

const enterpriseApiEndpoint59 =
  HttpApiEndpoint.get("getTenantInvitationOptions", "/v1/tenants/:tenantId/invitation-options", {
      error: EnterpriseTenantReadErrors,
      params: TenantParam,
      success: InvitationOptionsResponse,
    });

const enterpriseApiEndpoint60 =
  HttpApiEndpoint.post(
      "resendTenantInvitation",
      "/v1/tenants/:tenantId/invitations/:invitationId/resend",
      {
        error: EnterpriseTenantWriteErrors,
        params: TenantInvitationParam,
        success: ResendTenantInvitationResponse,
      },
    );

const enterpriseApiEndpoint61 =
  HttpApiEndpoint.delete(
      "cancelTenantInvitation",
      "/v1/tenants/:tenantId/invitations/:invitationId",
      {
        error: EnterpriseTenantWriteErrors,
        params: TenantInvitationParam,
        success: OkResponse,
      },
    );

const enterpriseApiEndpoint62 =
  HttpApiEndpoint.get("getTenantOwnershipTransfer", "/v1/tenants/:tenantId/ownership-transfer", {
      error: EnterpriseTenantReadErrors,
      params: TenantParam,
      success: TenantOwnershipTransferResponse,
    });

const enterpriseApiEndpoint63 =
  HttpApiEndpoint.post(
      "requestTenantOwnershipTransfer",
      "/v1/tenants/:tenantId/ownership-transfer",
      {
        error: EnterpriseTenantWriteErrors,
        params: TenantParam,
        payload: RequestTenantOwnershipTransferRequest,
        success: RequestTenantOwnershipTransferResponse,
      },
    );

const enterpriseApiEndpoint64 =
  HttpApiEndpoint.delete(
      "cancelTenantOwnershipTransfer",
      "/v1/tenants/:tenantId/ownership-transfer",
      {
        error: EnterpriseTenantWriteErrors,
        params: TenantParam,
        success: OkResponse,
      },
    );

const enterpriseApiEndpoint65 =
  HttpApiEndpoint.post("acceptTenantOwnershipTransfer", "/v1/ownership-transfer/accept", {
      error: [
        ...EnterpriseAuthRequiredErrors,
        ...EnterpriseDbErrors,
        EnterpriseBadRequest.pipe(HttpApiSchema.status(400)),
        EnterpriseNotFound.pipe(HttpApiSchema.status(404)),
        EnterpriseForbidden.pipe(HttpApiSchema.status(403)),
        EnterpriseConflict.pipe(HttpApiSchema.status(409)),
      ],
      payload: AcceptTenantOwnershipTransferRequest,
      success: AcceptTenantOwnershipTransferResponse,
    });

const enterpriseApiEndpoint66 =
  HttpApiEndpoint.get("previewTenantOwnershipTransfer", "/v1/ownership-transfer/preview", {
      error: EnterpriseNoDomainErrors,
      query: OwnershipTransferPreviewQuery,
      success: OwnershipTransferPreviewResponse,
    });

const enterpriseApiEndpoint67 =
  HttpApiEndpoint.patch("patchTenantAccount", "/v1/tenants/:tenantId/accounts/:accountId", {
      error: EnterpriseTenantWriteErrors,
      params: TenantAccountParam,
      payload: PatchTenantAccountRequest,
      success: OkResponse,
    });

const enterpriseApiEndpoint68 =
  HttpApiEndpoint.delete("removeTenantAccount", "/v1/tenants/:tenantId/accounts/:accountId", {
      error: EnterpriseTenantAccountRemoveErrors,
      params: TenantAccountParam,
      success: OkResponse,
    });

const enterpriseApiEndpoint69 =
  HttpApiEndpoint.get("getEnrollment", "/v1/enrollment/:id", {
      error: EnterprisePublicNotFoundErrors,
      params: IdParam,
      query: EnrollmentQuery,
      success: EnrollmentResponse,
    });

const enterpriseApiEndpoint70 =
  HttpApiEndpoint.get("getAppleEnrollmentProfile", "/v1/enrollment/:id/apple.mobileconfig", {
      error: EnterprisePublicEnrollmentProfileErrors,
      params: IdParam,
      query: EnrollmentQuery,
      success: AppleEnrollmentProfileResponse,
    });

const enterpriseApiEndpoint71 =
  HttpApiEndpoint.get("getAdeEnrollmentProfile", "/v1/abm/ade/:token", {
      error: EnterprisePublicAdeProfileErrors,
      params: { token: Schema.String },
      success: AppleEnrollmentProfileResponse,
    });

const enterpriseApiEndpoint72 =
  HttpApiEndpoint.get("getTenantScepCa", "/v1/tenants/:tenantId/identity/scep", {
      error: EnterpriseTenantReadErrors,
      params: TenantParam,
      success: TenantScepCaInfo,
    });

const enterpriseApiEndpoint73 =
  HttpApiEndpoint.post("rotateTenantScepCa", "/v1/tenants/:tenantId/identity/scep/rotate", {
      error: EnterpriseTenantWriteErrors,
      params: TenantParam,
      success: TenantScepCaInfo,
    });

const enterpriseApiEndpoint74 =
  HttpApiEndpoint.put("importTenantScepCa", "/v1/tenants/:tenantId/identity/scep", {
      error: EnterpriseTenantWriteErrors,
      params: TenantParam,
      payload: ImportTenantScepCaRequest,
      success: TenantScepCaInfo,
    });

const enterpriseApiEndpoint75 =
  HttpApiEndpoint.get("getTenantEnrollment", "/v1/tenants/:tenantId/enrollment", {
      error: EnterpriseTenantReadErrors,
      params: TenantParam,
      success: TenantEnrollmentInfo,
    });

const enterpriseApiEndpoint76 =
  HttpApiEndpoint.get("listEnrollmentAttempts", "/v1/tenants/:tenantId/enrollment/attempts", {
      error: EnterpriseTenantReadErrors,
      params: TenantParam,
      query: Schema.Struct({ limit: Schema.optional(Schema.Number) }),
      success: EnrollmentAttemptsResponse,
    });

const enterpriseApiEndpoint77 =
  HttpApiEndpoint.patch("patchTenantEnrollment", "/v1/tenants/:tenantId/enrollment", {
      error: EnterpriseTenantWriteErrors,
      params: TenantParam,
      payload: PatchTenantEnrollmentRequest,
      success: OkResponse,
    });

const enterpriseApiEndpoint78 =
  HttpApiEndpoint.post("resetTenantEnrollment", "/v1/tenants/:tenantId/enrollment/reset", {
      error: EnterpriseTenantWriteErrors,
      params: TenantParam,
      success: IdResponse,
    });

const enterpriseApiEndpoint79 =
  HttpApiEndpoint.get("getAppleByodConfig", "/v1/tenants/:tenantId/apple/byod", {
      error: EnterpriseTenantReadErrors,
      params: TenantParam,
      success: AppleByodConfigInfo,
    });

const enterpriseApiEndpoint80 =
  HttpApiEndpoint.patch("patchAppleByodConfig", "/v1/tenants/:tenantId/apple/byod", {
      error: EnterpriseTenantWriteErrors,
      params: TenantParam,
      payload: PatchAppleByodConfigRequest,
      success: AppleByodConfigInfo,
    });

const enterpriseApiEndpoint81 =
  HttpApiEndpoint.post("testAppleByodConfig", "/v1/tenants/:tenantId/apple/byod/test", {
      error: EnterpriseTenantWriteErrors,
      params: TenantParam,
      payload: TestAppleByodConfigRequest,
      success: AppleByodTestResult,
    });

const enterpriseApiEndpoint82 =
  HttpApiEndpoint.post(
      "confirmAppleByodHardware",
      "/v1/tenants/:tenantId/apple/byod/validation",
      {
        error: EnterpriseTenantWriteErrors,
        params: TenantParam,
        payload: ConfirmAppleByodHardwareRequest,
        success: AppleByodConfigInfo,
      },
    );

const enterpriseApiEndpoint83 =
  HttpApiEndpoint.get("getApns", "/v1/tenants/:tenantId/apns", {
      error: EnterpriseTenantReadErrors,
      params: TenantParam,
      success: ApnsInfo,
    });

const enterpriseApiEndpoint84 =
  HttpApiEndpoint.get("getApnsIdentity", "/v1/tenants/:tenantId/apns/identity", {
      error: EnterpriseApnsIdentityErrors,
      params: TenantParam,
      success: ApnsIdentityStatus,
    });

const enterpriseApiEndpoint85 =
  HttpApiEndpoint.get("getApnsCsr", "/v1/tenants/:tenantId/apns/csr", {
      error: EnterpriseApnsErrors,
      params: TenantParam,
      success: ApnsCsrResponse,
    });

const enterpriseApiEndpoint86 =
  HttpApiEndpoint.post("uploadApns", "/v1/tenants/:tenantId/apns", {
      error: EnterpriseApnsErrors,
      params: TenantParam,
      payload: UploadApnsRequest,
      success: OkResponse,
    });

const enterpriseApiEndpoint87 =
  HttpApiEndpoint.get("getTenantAndroid", "/v1/tenants/:tenantId/android", {
      error: EnterpriseAndroidReadErrors,
      params: TenantParam,
      success: AndroidEnterpriseInfo,
    });

const enterpriseApiEndpoint88 =
  HttpApiEndpoint.patch("patchTenantAndroid", "/v1/tenants/:tenantId/android", {
      /**
       * `enabled` flips delivery, `provisioningMode` decides how devices
       * enrolled from now on are provisioned, and `disconnect` deletes the
       * Google enterprise. Disconnecting is destructive, so it requires a
       * step-up grant in addition to tenant-delete permission.
       */
      error: [...EnterpriseAndroidErrors, ...EnterpriseStepUpRequired],
      params: TenantParam,
      payload: PatchTenantAndroidRequest,
      success: OkResponse,
    });

const enterpriseApiEndpoint89 =
  HttpApiEndpoint.post("createAndroidSignup", "/v1/tenants/:tenantId/android/signup", {
      error: EnterpriseAndroidErrors,
      params: TenantParam,
      success: AndroidSignupResponse,
    });

const enterpriseApiEndpoint90 =
  HttpApiEndpoint.post("syncTenantAndroid", "/v1/tenants/:tenantId/android/sync", {
      error: EnterpriseAndroidErrors,
      params: TenantParam,
      success: AndroidSyncResponse,
    });

const enterpriseApiEndpoint91 =
  HttpApiEndpoint.get("getAppleBusinessManager", "/v1/tenants/:tenantId/abm", {
      error: EnterpriseAppleReadErrors,
      params: TenantParam,
      success: AppleBusinessManagerInfo,
    });

const enterpriseApiEndpoint92 =
  HttpApiEndpoint.put("uploadAppleBusinessManagerToken", "/v1/tenants/:tenantId/abm/token", {
      error: EnterpriseAppleWriteErrors,
      params: TenantParam,
      payload: UploadAppleBusinessManagerTokenRequest,
      success: AppleBusinessManagerInfo,
    });

const enterpriseApiEndpoint93 =
  HttpApiEndpoint.delete("deleteAppleBusinessManagerToken", "/v1/tenants/:tenantId/abm/token", {
      error: EnterpriseAppleWriteErrors,
      params: TenantParam,
      success: OkResponse,
    });

const enterpriseApiEndpoint94 =
  HttpApiEndpoint.post("syncAppleBusinessManager", "/v1/tenants/:tenantId/abm/sync", {
      error: EnterpriseAppleWriteErrors,
      params: TenantParam,
      success: AppleBusinessManagerSyncResponse,
    });

const enterpriseApiEndpoint95 =
  HttpApiEndpoint.get("listAbmDevices", "/v1/tenants/:tenantId/abm/devices", {
      error: EnterpriseAppleReadErrors,
      params: TenantParam,
      success: AbmDevicesResponse,
    });

const enterpriseApiEndpoint96 =
  HttpApiEndpoint.get("getAbmDevice", "/v1/tenants/:tenantId/abm/devices/:serial", {
      error: EnterpriseAppleReadErrors,
      params: TenantSerialParam,
      success: AbmDeviceInfo,
    });

const enterpriseApiEndpoint97 =
  HttpApiEndpoint.post(
      "assignAppleBusinessManagerDevice",
      "/v1/tenants/:tenantId/abm/devices/:serial/assign",
      {
        error: EnterpriseAppleWriteErrors,
        params: TenantSerialParam,
        success: AbmAssignDeviceResponse,
      },
    );

const enterpriseApiEndpoint98 =
  HttpApiEndpoint.get(
      "getAbmDeviceProfileUrl",
      "/v1/tenants/:tenantId/abm/devices/:serial/profile-url",
      {
        error: EnterpriseAppleWriteErrors,
        params: TenantSerialParam,
        success: AbmProfileUrlResponse,
      },
    );

const enterpriseApiEndpoint99 =
  HttpApiEndpoint.get(
      "getAppleFdeEscrowKey",
      "/v1/tenants/:tenantId/apple/filevault-escrow-key",
      {
        error: EnterpriseAppleReadErrors,
        params: TenantParam,
        success: AppleFdeEscrowKeyInfo,
      },
    );

const enterpriseApiEndpoint100 =
  HttpApiEndpoint.post(
      "generateAppleFdeEscrowKey",
      "/v1/tenants/:tenantId/apple/filevault-escrow-key",
      {
        error: EnterpriseAppleWriteErrors,
        params: TenantParam,
        success: AppleFdeEscrowKeyInfo,
      },
    );

const enterpriseApiEndpoint101 =
  HttpApiEndpoint.put(
      "uploadAppleFdeEscrowKey",
      "/v1/tenants/:tenantId/apple/filevault-escrow-key",
      {
        error: EnterpriseAppleWriteErrors,
        params: TenantParam,
        payload: UploadAppleFdeEscrowKeyRequest,
        success: AppleFdeEscrowKeyInfo,
      },
    );

const enterpriseApiEndpoint102 =
  HttpApiEndpoint.get("getVpp", "/v1/tenants/:tenantId/vpp", {
      error: EnterpriseAppleReadErrors,
      params: TenantParam,
      success: VppInfo,
    });

const enterpriseApiEndpoint103 =
  HttpApiEndpoint.put("uploadVppToken", "/v1/tenants/:tenantId/vpp/token", {
      error: EnterpriseAppleWriteErrors,
      params: TenantParam,
      payload: UploadVppTokenRequest,
      success: VppInfo,
    });

const enterpriseApiEndpoint104 =
  HttpApiEndpoint.delete("deleteVppToken", "/v1/tenants/:tenantId/vpp/token", {
      error: EnterpriseAppleWriteErrors,
      params: TenantParam,
      success: OkResponse,
    });

const enterpriseApiEndpoint105 =
  HttpApiEndpoint.post("syncVpp", "/v1/tenants/:tenantId/vpp/sync", {
      error: EnterpriseAppleWriteErrors,
      params: TenantParam,
      success: VppSyncResponse,
    });

const enterpriseApiEndpoint106 =
  HttpApiEndpoint.get("listVppAssets", "/v1/tenants/:tenantId/vpp/assets", {
      error: EnterpriseAppleReadErrors,
      params: TenantParam,
      success: VppAssetsResponse,
    });

const enterpriseApiEndpoint107 =
  HttpApiEndpoint.get("listVppAssignments", "/v1/tenants/:tenantId/vpp/assignments", {
      error: EnterpriseAppleReadErrors,
      params: TenantParam,
      success: VppAssignmentsResponse,
    });

const enterpriseApiEndpoint108 =
  HttpApiEndpoint.post("installVppAsset", "/v1/tenants/:tenantId/vpp/assets/:adamId/install", {
      error: EnterpriseAppleWriteErrors,
      params: TenantAdamIdParam,
      payload: VppInstallRequest,
      success: VppInstallResponse,
    });

const enterpriseApiEndpoint109 =
  HttpApiEndpoint.post("releaseVppAsset", "/v1/tenants/:tenantId/vpp/assets/:adamId/release", {
      error: EnterpriseAppleWriteErrors,
      params: TenantAdamIdParam,
      payload: VppReleaseRequest,
      success: VppReleaseResponse,
    });

const enterpriseApiEndpoint110 =
  HttpApiEndpoint.get("search", "/v1/tenants/:tenantId/search", {
      error: EnterpriseTenantReadErrors,
      params: TenantParam,
      query: Schema.Struct({
        q: Schema.optional(Schema.String),
        limit: Schema.optional(Schema.Number),
      }),
      success: SearchResult,
    });

const enterpriseApiEndpoint111 =
  HttpApiEndpoint.get("listDevices", "/v1/tenants/:tenantId/devices", {
      error: EnterpriseTenantReadErrors,
      params: TenantParam,
      query: LegacyListQuery,
      success: DeviceListResponse,
    });

const enterpriseApiEndpoint112 =
  HttpApiEndpoint.get("searchDevices", "/v1/tenants/:tenantId/devices/search", {
      error: EnterpriseTenantValidatedReadErrors,
      params: TenantParam,
      query: DeviceSearchQuery,
      success: DeviceSearchResponse,
    });

const enterpriseApiEndpoint113 =
  HttpApiEndpoint.get("listDashboards", "/v1/tenants/:tenantId/dashboards", {
      error: EnterpriseTenantReadErrors,
      params: TenantParam,
      success: DashboardListResponse,
    });

const enterpriseApiEndpoint114 =
  HttpApiEndpoint.post("createDashboard", "/v1/tenants/:tenantId/dashboards", {
      error: EnterpriseTenantWriteErrors,
      params: TenantParam,
      payload: CreateDashboardRequest,
      success: Schema.Struct({ id: Schema.String }),
    });

const enterpriseApiEndpoint115 =
  HttpApiEndpoint.get("getDashboard", "/v1/tenants/:tenantId/dashboards/:dashboardId", {
      error: EnterpriseTenantReadErrors,
      params: TenantDashboardParam,
      success: Dashboard,
    });

const enterpriseApiEndpoint116 =
  HttpApiEndpoint.patch("patchDashboard", "/v1/tenants/:tenantId/dashboards/:dashboardId", {
      error: EnterpriseTenantWriteErrors,
      params: TenantDashboardParam,
      payload: PatchDashboardRequest,
      success: OkResponse,
    });

const enterpriseApiEndpoint117 =
  HttpApiEndpoint.delete("deleteDashboard", "/v1/tenants/:tenantId/dashboards/:dashboardId", {
      error: EnterpriseTenantWriteErrors,
      params: TenantDashboardParam,
      success: OkResponse,
    });

const enterpriseApiEndpoint118 =
  HttpApiEndpoint.post(
      "createDashboardWidget",
      "/v1/tenants/:tenantId/dashboards/:dashboardId/widgets",
      {
        error: EnterpriseTenantWriteErrors,
        params: TenantDashboardParam,
        payload: CreateDashboardWidgetRequest,
        success: DashboardWidget,
      },
    );

const enterpriseApiEndpoint119 =
  HttpApiEndpoint.patch(
      "patchDashboardWidget",
      "/v1/tenants/:tenantId/dashboards/:dashboardId/widgets/:widgetId",
      {
        error: EnterpriseTenantWriteErrors,
        params: TenantDashboardWidgetParam,
        payload: PatchDashboardWidgetRequest,
        success: DashboardWidget,
      },
    );

const enterpriseApiEndpoint120 =
  HttpApiEndpoint.delete(
      "deleteDashboardWidget",
      "/v1/tenants/:tenantId/dashboards/:dashboardId/widgets/:widgetId",
      {
        error: EnterpriseTenantWriteErrors,
        params: TenantDashboardWidgetParam,
        success: OkResponse,
      },
    );

const enterpriseApiEndpoint121 =
  HttpApiEndpoint.patch(
      "patchDashboardLayout",
      "/v1/tenants/:tenantId/dashboards/:dashboardId/layout",
      {
        error: EnterpriseTenantWriteErrors,
        params: TenantDashboardParam,
        payload: DashboardLayoutRequest,
        success: OkResponse,
      },
    );

const enterpriseApiEndpoint122 =
  HttpApiEndpoint.post("queryDashboard", "/v1/tenants/:tenantId/dashboard-query", {
      error: EnterpriseTenantReadErrors,
      params: TenantParam,
      payload: DashboardQueryRequest,
      success: DashboardQueryResponse,
    });

const enterpriseApiEndpoint123 =
  HttpApiEndpoint.get("exportDevices", "/v1/tenants/:tenantId/devices/export", {
      error: EnterpriseTenantValidatedReadErrors,
      params: TenantParam,
      query: DeviceSearchQuery,
      success: Schema.String.pipe(HttpApiSchema.asText({ contentType: "text/csv; charset=utf-8" })),
    });

const enterpriseApiEndpoint124 =
  HttpApiEndpoint.get("getDevice", "/v1/tenants/:tenantId/devices/:id", {
      error: EnterpriseTenantReadErrors,
      params: TenantDeviceParam,
      success: DeviceRow,
    });

const enterpriseApiEndpoint125 =
  HttpApiEndpoint.get(
      "listDeviceApplications",
      "/v1/tenants/:tenantId/devices/:id/applications",
      {
        error: EnterpriseTenantReadErrors,
        params: TenantDeviceParam,
        success: DeviceApplicationsResponse,
      },
    );

const enterpriseApiEndpoint126 =
  HttpApiEndpoint.get("getDeviceRecoveryKey", "/v1/tenants/:tenantId/devices/:id/recovery-key", {
      // Revealing a recovery key is a privileged, audited read. `write`
      // restricts the endpoint to owners/admins while still requiring the
      // caller to prove tenant membership.
      error: [...EnterpriseTenantWriteErrors, ...EnterpriseStepUpRequired],
      params: TenantDeviceParam,
      success: DeviceRecoveryKeyResponse,
    });

const enterpriseApiEndpoint127 =
  HttpApiEndpoint.get("getDeviceLocalAdmin", "/v1/tenants/:tenantId/devices/:id/local-admin", {
      error: [...EnterpriseTenantWriteErrors, ...EnterpriseStepUpRequired],
      params: TenantDeviceParam,
      success: DeviceLocalAdminResponse,
    });

const enterpriseApiEndpoint128 =
  HttpApiEndpoint.get(
      "getDeviceActivationLockBypassCode",
      "/v1/tenants/:tenantId/devices/:id/activation-lock-bypass-code",
      {
        // Same privilege, step-up and audit requirements as the recovery key.
        error: [...EnterpriseTenantWriteErrors, ...EnterpriseStepUpRequired],
        params: TenantDeviceParam,
        success: DeviceActivationLockBypassCodeResponse,
      },
    );

const enterpriseApiEndpoint129 =
  HttpApiEndpoint.get(
      "getDeviceEffectivePolicy",
      "/v1/tenants/:tenantId/devices/:id/effective-policy",
      {
        error: EnterpriseTenantReadErrors,
        params: TenantDeviceParam,
        success: EffectivePolicyResponse,
      },
    );

const enterpriseApiEndpoint130 =
  HttpApiEndpoint.delete("deleteDevices", "/v1/tenants/:tenantId/devices", {
      error: EnterpriseTenantWriteErrors,
      params: TenantParam,
      payload: IdsRequest,
      success: OkResponse,
    });

const enterpriseApiEndpoint131 =
  HttpApiEndpoint.get(
      "listDevicePreRegistrations",
      "/v1/tenants/:tenantId/device-pre-registrations",
      {
        error: EnterpriseTenantReadErrors,
        params: TenantParam,
        success: DevicePreRegistrationListResponse,
      },
    );

const enterpriseApiEndpoint132 =
  HttpApiEndpoint.post(
      "importDevicePreRegistrations",
      "/v1/tenants/:tenantId/device-pre-registrations/import",
      {
        error: EnterpriseTenantWriteErrors,
        params: TenantParam,
        payload: DevicePreRegistrationImportRequest,
        success: DevicePreRegistrationImportResponse,
      },
    );

const enterpriseApiEndpoint133 =
  HttpApiEndpoint.delete(
      "deleteDevicePreRegistration",
      "/v1/tenants/:tenantId/device-pre-registrations/:id",
      {
        error: EnterpriseTenantWriteErrors,
        params: TenantPreRegistrationParam,
        success: OkResponse,
      },
    );

const enterpriseApiEndpoint134 =
  HttpApiEndpoint.delete(
      "deleteDevicePreRegistrations",
      "/v1/tenants/:tenantId/device-pre-registrations",
      {
        error: EnterpriseTenantWriteErrors,
        params: TenantParam,
        payload: IdsRequest,
        success: OkResponse,
      },
    );

const enterpriseApiEndpoint135 =
  HttpApiEndpoint.patch("patchDevice", "/v1/tenants/:tenantId/devices/:id", {
      error: EnterpriseTenantWriteErrors,
      params: TenantDeviceParam,
      payload: PatchDeviceRequest,
      success: OkResponse,
    });

const enterpriseApiEndpoint136 =
  HttpApiEndpoint.get("listDeviceCommands", "/v1/tenants/:tenantId/devices/:id/commands", {
      error: EnterpriseTenantReadErrors,
      params: TenantDeviceParam,
      success: DeviceCommandsResponse,
    });

const enterpriseApiEndpoint137 =
  HttpApiEndpoint.get(
      "listDeviceDeclarations",
      "/v1/tenants/:tenantId/devices/:id/declarations",
      {
        error: EnterpriseTenantReadErrors,
        params: TenantDeviceParam,
        success: DeviceDeclarationsResponse,
      },
    );

const enterpriseApiEndpoint138 =
  HttpApiEndpoint.get("listDeviceAppleUsers", "/v1/tenants/:tenantId/devices/:id/apple-users", {
      error: EnterpriseTenantReadErrors,
      params: TenantDeviceParam,
      success: AppleDeviceUsersResponse,
    });

const enterpriseApiEndpoint139 =
  HttpApiEndpoint.post(
      "deviceAppleUserAction",
      "/v1/tenants/:tenantId/devices/:id/apple-users/:userId/action",
      {
        // `refresh-profiles` queues a command, so it needs the write role; it
        // is not destructive enough to demand a step-up (device `sync` and
        // `refresh-applications` do not either).
        error: EnterpriseTenantWriteErrors,
        params: TenantDeviceUserParam,
        payload: AppleUserActionRequest,
        success: AppleUserActionResponse,
      },
    );

const enterpriseApiEndpoint140 =
  HttpApiEndpoint.put(
      "bindAppleUserIdentity",
      "/v1/tenants/:tenantId/devices/:id/apple-users/:userId/identity",
      {
        /**
         * Binds a macOS/Shared iPad user channel to a directory person. User
         * scope is only delivered to a bound channel; an operator binding is
         * audited and recorded as `manual`.
         */
        error: EnterpriseTenantWriteErrors,
        params: TenantDeviceUserParam,
        payload: BindAppleUserIdentityRequest,
        success: OkResponse,
      },
    );

const enterpriseApiEndpoint141 =
  HttpApiEndpoint.delete(
      "unbindAppleUserIdentity",
      "/v1/tenants/:tenantId/devices/:id/apple-users/:userId/identity",
      {
        error: EnterpriseTenantWriteErrors,
        params: TenantDeviceUserParam,
        success: OkResponse,
      },
    );

const enterpriseApiEndpoint142 =
  HttpApiEndpoint.post("deviceUnenroll", "/v1/tenants/:tenantId/devices/:id/unenroll", {
      // Android unenrolment is a Google API call: it can require a step-up
      // grant and can fail because the integration is unavailable.
      error: [...EnterpriseAndroidErrors, ...EnterpriseStepUpRequired],
      params: TenantDeviceParam,
      success: OkResponse,
    });

const enterpriseApiEndpoint143 =
  HttpApiEndpoint.get("getDeviceHealth", "/v1/tenants/:tenantId/devices/:id/health", {
      error: EnterpriseTenantReadErrors,
      params: TenantDeviceParam,
      success: DeviceHealthResponse,
    });

const enterpriseApiEndpoint144 =
  HttpApiEndpoint.get("getDeviceActivity", "/v1/tenants/:tenantId/devices/:id/activity", {
      error: EnterpriseTenantValidatedReadErrors,
      params: TenantDeviceParam,
      query: Schema.Struct({
        limit: Schema.optional(Schema.Number),
        /**
         * Opaque keyset position returned as `nextCursor` by the previous
         * page. Keyset paging never re-reads the events already delivered.
         */
        cursor: Schema.optional(Schema.String),
        /**
         * Retired offset paging. Only `0` (the first page) is still accepted;
         * deeper pages must use `cursor`.
         */
        offset: Schema.optional(Schema.Number),
      }),
      success: DeviceActivityResponse,
    });

const enterpriseApiEndpoint145 =
  HttpApiEndpoint.post(
      "revokeDeviceIdentity",
      "/v1/tenants/:tenantId/devices/:id/revoke-identity",
      {
        error: EnterpriseTenantWriteErrors,
        params: TenantDeviceParam,
        success: DeviceIdentityRevokeResponse,
      },
    );

const enterpriseApiEndpoint146 =
  HttpApiEndpoint.get("getDeviceHealthSummary", "/v1/tenants/:tenantId/device-health", {
      error: EnterpriseTenantReadErrors,
      params: TenantParam,
      success: DeviceHealthSummaryResponse,
    });

const enterpriseApiEndpoint147 =
  HttpApiEndpoint.get("getDevicePushHealth", "/v1/tenants/:tenantId/push-health", {
      error: EnterpriseTenantReadErrors,
      params: TenantParam,
      success: DevicePushHealthResponse,
    });

const enterpriseApiEndpoint148 =
  HttpApiEndpoint.get("getCredentialHealth", "/v1/tenants/:tenantId/credential-health", {
      error: EnterpriseTenantReadErrors,
      params: TenantParam,
      success: CredentialHealthResponse,
    });

const enterpriseApiEndpoint149 =
  HttpApiEndpoint.get("listDirectory", "/v1/tenants/:tenantId/directory", {
      error: EnterpriseTenantReadErrors,
      params: TenantParam,
      query: LegacyListQuery,
      success: DirectoryResponse,
    });

const enterpriseApiEndpoint150 =
  HttpApiEndpoint.get("getDeviceUsers", "/v1/tenants/:tenantId/devices/:id/users", {
      error: EnterpriseTenantReadErrors,
      params: TenantDeviceParam,
      success: DeviceUsersResponse,
    });

const enterpriseApiEndpoint151 =
  HttpApiEndpoint.put("setDeviceUsers", "/v1/tenants/:tenantId/devices/:id/users", {
      error: EnterpriseTenantWriteErrors,
      params: TenantDeviceParam,
      payload: SetDeviceUsersRequest,
      success: DeviceUsersResponse,
    });

const enterpriseApiEndpoint152 =
  HttpApiEndpoint.get("getPolicyAssignments", "/v1/tenants/:tenantId/policies/:id/assignments", {
      error: EnterpriseTenantReadErrors,
      params: TenantPolicyParam,
      success: PolicyAssignmentsResponse,
    });

const enterpriseApiEndpoint153 =
  HttpApiEndpoint.get("listPolicies", "/v1/tenants/:tenantId/policies", {
      error: EnterpriseTenantReadErrors,
      params: TenantParam,
      query: LegacyListQuery,
      success: PolicyListResponse,
    });

const enterpriseApiEndpoint154 =
  HttpApiEndpoint.get("getPolicy", "/v1/tenants/:tenantId/policies/:id", {
      error: EnterpriseTenantReadErrors,
      params: TenantPolicyParam,
      success: PolicyRow,
    });

const enterpriseApiEndpoint155 =
  HttpApiEndpoint.post("createPolicy", "/v1/tenants/:tenantId/policies", {
      error: EnterpriseTenantWriteErrors,
      params: TenantParam,
      payload: CreatePolicyRequest,
      success: IdResponse,
    });

const enterpriseApiEndpoint156 =
  HttpApiEndpoint.patch("patchPolicy", "/v1/tenants/:tenantId/policies/:id", {
      error: EnterpriseConditionalWriteErrors,
      params: TenantPolicyParam,
      payload: PatchPolicyRequest,
      success: OkResponse,
    });

const enterpriseApiEndpoint157 =
  HttpApiEndpoint.post(
      "uploadPolicyApplication",
      "/v1/tenants/:tenantId/policies/:id/applications",
      {
        error: EnterprisePolicyApplicationUploadErrors,
        params: TenantPolicyParam,
        payload: UploadPolicyApplicationRequest,
        success: PolicyApplicationObject,
      },
    );

const enterpriseApiEndpoint158 =
  HttpApiEndpoint.get(
      "downloadPolicyApplication",
      "/v1/tenants/:tenantId/policies/:id/applications/:sha256",
      {
        error: EnterprisePolicyApplicationDownloadErrors,
        params: TenantPolicyApplicationParam,
        success: DownloadPolicyApplicationResponse,
      },
    );

const enterpriseApiEndpoint159 =
  HttpApiEndpoint.get("listApplications", "/v1/tenants/:tenantId/applications", {
      error: EnterpriseTenantReadErrors,
      params: TenantParam,
      query: LegacyListQuery,
      success: ApplicationListResponse,
    });

const enterpriseApiEndpoint160 =
  HttpApiEndpoint.get("getApplicationInventory", "/v1/tenants/:tenantId/applications/inventory", {
      error: EnterpriseTenantReadErrors,
      params: TenantParam,
      query: ApplicationInventoryQuery,
      success: ApplicationInventoryResponse,
    });

const enterpriseApiEndpoint161 =
  HttpApiEndpoint.get("getApplication", "/v1/tenants/:tenantId/applications/:id", {
      error: EnterpriseTenantReadErrors,
      params: TenantApplicationParam,
      success: ApplicationNode,
    });

const enterpriseApiEndpoint162 =
  HttpApiEndpoint.post("createApplication", "/v1/tenants/:tenantId/applications", {
      error: EnterpriseApplicationErrors,
      params: TenantParam,
      payload: CreateApplicationRequest,
      success: IdResponse,
    });

const enterpriseApiEndpoint163 =
  HttpApiEndpoint.patch("saveApplication", "/v1/tenants/:tenantId/applications/:id", {
      error: EnterpriseConditionalWriteErrors,
      params: TenantApplicationParam,
      payload: SaveApplicationRequest,
      success: OkResponse,
    });

const enterpriseApiEndpoint164 =
  HttpApiEndpoint.delete("deleteApplications", "/v1/tenants/:tenantId/applications", {
      error: EnterpriseTenantWriteErrors,
      params: TenantParam,
      payload: IdsRequest,
      success: BulkOperationResult,
    });

const enterpriseApiEndpoint165 =
  HttpApiEndpoint.patch(
      "patchApplicationStorefronts",
      "/v1/tenants/:tenantId/applications/:id/storefronts",
      {
        error: EnterpriseApplicationErrors,
        params: TenantApplicationParam,
        payload: PatchApplicationStorefrontsRequest,
        success: ApplicationStorefrontListResponse,
      },
    );

const enterpriseApiEndpoint166 =
  HttpApiEndpoint.post(
      "refreshApplicationStorefronts",
      "/v1/tenants/:tenantId/applications/:id/storefronts/refresh",
      {
        error: EnterpriseApplicationErrors,
        params: TenantApplicationParam,
        payload: RefreshApplicationStorefrontsRequest,
        success: ApplicationStorefrontRefreshResult,
      },
    );

const enterpriseApiEndpoint167 =
  HttpApiEndpoint.post(
      "unlinkApplicationAssignments",
      "/v1/tenants/:tenantId/applications/:id/unlink",
      {
        error: EnterpriseApplicationErrors,
        params: TenantApplicationParam,
        payload: UnlinkApplicationRequest,
        success: UnlinkApplicationResult,
      },
    );

const enterpriseApiEndpoint168 =
  HttpApiEndpoint.patch(
      "patchPolicyAssignments",
      "/v1/tenants/:tenantId/policies/:id/assignments",
      {
        error: EnterpriseTenantWriteErrors,
        params: TenantPolicyParam,
        payload: PatchPolicyAssignmentsRequest,
        success: OkResponse,
      },
    );

const enterpriseApiEndpoint169 =
  HttpApiEndpoint.get("listPolicyDeployments", "/v1/tenants/:tenantId/policies/:id/deployments", {
      error: EnterpriseTenantReadErrors,
      params: TenantPolicyParam,
      success: PolicyDeploymentsResponse,
    });

const enterpriseApiEndpoint170 =
  HttpApiEndpoint.post(
      "rollbackPolicy",
      "/v1/tenants/:tenantId/policies/:id/deployments/:deploymentId/rollback",
      {
        error: EnterpriseTenantWriteErrors,
        params: TenantDeploymentParam,
        success: OkResponse,
      },
    );

const enterpriseApiEndpoint171 =
  HttpApiEndpoint.post("syncPolicies", "/v1/tenants/:tenantId/policies/sync", {
      error: EnterpriseTenantWriteErrors,
      params: TenantParam,
      payload: IdsRequest,
      success: OkResponse,
    });

const enterpriseApiEndpoint172 =
  HttpApiEndpoint.post("duplicatePolicy", "/v1/tenants/:tenantId/policies/:id/duplicate", {
      error: EnterpriseTenantWriteErrors,
      params: TenantPolicyParam,
      payload: DuplicateRequest,
      success: IdResponse,
    });

const enterpriseApiEndpoint173 =
  HttpApiEndpoint.get("storageUsage", "/v1/tenants/:tenantId/storage", {
      error: EnterpriseTenantReadErrors,
      params: TenantParam,
      query: StorageUsageQuery,
      success: StorageUsageResponse,
    });

const enterpriseApiEndpoint174 =
  HttpApiEndpoint.get("billing", "/v1/tenants/:tenantId/billing", {
      error: EnterpriseTenantReadErrors,
      params: TenantParam,
      success: BillingSummary,
    });

const enterpriseApiEndpoint175 =
  HttpApiEndpoint.post("billingPortal", "/v1/tenants/:tenantId/billing/portal", {
      error: [...EnterpriseBillingPortalErrors, ...EnterpriseStepUpRequired],
      params: TenantParam,
      payload: BillingPortalRequest,
      success: BillingPortalResponse,
    });

const enterpriseApiEndpoint176 =
  HttpApiEndpoint.post("billingCheckout", "/v1/tenants/:tenantId/billing/checkout", {
      error: [...EnterpriseBillingPortalErrors, ...EnterpriseStepUpRequired],
      params: TenantParam,
      payload: BillingCheckoutRequest,
      success: BillingCheckoutResponse,
    });

const enterpriseApiEndpoint177 =
  HttpApiEndpoint.get("billingInvoices", "/v1/tenants/:tenantId/billing/invoices", {
      error: EnterpriseBillingReadErrors,
      params: TenantParam,
      success: BillingInvoicesResponse,
    });

type EnterpriseApiEndpoints =
  | (typeof enterpriseApiEndpoint1)
  | (typeof enterpriseApiEndpoint2)
  | (typeof enterpriseApiEndpoint3)
  | (typeof enterpriseApiEndpoint4)
  | (typeof enterpriseApiEndpoint5)
  | (typeof enterpriseApiEndpoint6)
  | (typeof enterpriseApiEndpoint7)
  | (typeof enterpriseApiEndpoint8)
  | (typeof enterpriseApiEndpoint9)
  | (typeof enterpriseApiEndpoint10)
  | (typeof enterpriseApiEndpoint11)
  | (typeof enterpriseApiEndpoint12)
  | (typeof enterpriseApiEndpoint13)
  | (typeof enterpriseApiEndpoint14)
  | (typeof enterpriseApiEndpoint15)
  | (typeof enterpriseApiEndpoint16)
  | (typeof enterpriseApiEndpoint17)
  | (typeof enterpriseApiEndpoint18)
  | (typeof enterpriseApiEndpoint19)
  | (typeof enterpriseApiEndpoint20)
  | (typeof enterpriseApiEndpoint21)
  | (typeof enterpriseApiEndpoint22)
  | (typeof enterpriseApiEndpoint23)
  | (typeof enterpriseApiEndpoint24)
  | (typeof enterpriseApiEndpoint25)
  | (typeof enterpriseApiEndpoint26)
  | (typeof enterpriseApiEndpoint27)
  | (typeof enterpriseApiEndpoint28)
  | (typeof enterpriseApiEndpoint29)
  | (typeof enterpriseApiEndpoint30)
  | (typeof enterpriseApiEndpoint31)
  | (typeof enterpriseApiEndpoint32)
  | (typeof enterpriseApiEndpoint33)
  | (typeof enterpriseApiEndpoint34)
  | (typeof enterpriseApiEndpoint35)
  | (typeof enterpriseApiEndpoint36)
  | (typeof enterpriseApiEndpoint37)
  | (typeof enterpriseApiEndpoint38)
  | (typeof enterpriseApiEndpoint39)
  | (typeof enterpriseApiEndpoint40)
  | (typeof enterpriseApiEndpoint41)
  | (typeof enterpriseApiEndpoint42)
  | (typeof enterpriseApiEndpoint43)
  | (typeof enterpriseApiEndpoint44)
  | (typeof enterpriseApiEndpoint45)
  | (typeof enterpriseApiEndpoint46)
  | (typeof enterpriseApiEndpoint47)
  | (typeof enterpriseApiEndpoint48)
  | (typeof enterpriseApiEndpoint49)
  | (typeof enterpriseApiEndpoint50)
  | (typeof enterpriseApiEndpoint51)
  | (typeof enterpriseApiEndpoint52)
  | (typeof enterpriseApiEndpoint53)
  | (typeof enterpriseApiEndpoint54)
  | (typeof enterpriseApiEndpoint55)
  | (typeof enterpriseApiEndpoint56)
  | (typeof enterpriseApiEndpoint57)
  | (typeof enterpriseApiEndpoint58)
  | (typeof enterpriseApiEndpoint59)
  | (typeof enterpriseApiEndpoint60)
  | (typeof enterpriseApiEndpoint61)
  | (typeof enterpriseApiEndpoint62)
  | (typeof enterpriseApiEndpoint63)
  | (typeof enterpriseApiEndpoint64)
  | (typeof enterpriseApiEndpoint65)
  | (typeof enterpriseApiEndpoint66)
  | (typeof enterpriseApiEndpoint67)
  | (typeof enterpriseApiEndpoint68)
  | (typeof enterpriseApiEndpoint69)
  | (typeof enterpriseApiEndpoint70)
  | (typeof enterpriseApiEndpoint71)
  | (typeof enterpriseApiEndpoint72)
  | (typeof enterpriseApiEndpoint73)
  | (typeof enterpriseApiEndpoint74)
  | (typeof enterpriseApiEndpoint75)
  | (typeof enterpriseApiEndpoint76)
  | (typeof enterpriseApiEndpoint77)
  | (typeof enterpriseApiEndpoint78)
  | (typeof enterpriseApiEndpoint79)
  | (typeof enterpriseApiEndpoint80)
  | (typeof enterpriseApiEndpoint81)
  | (typeof enterpriseApiEndpoint82)
  | (typeof enterpriseApiEndpoint83)
  | (typeof enterpriseApiEndpoint84)
  | (typeof enterpriseApiEndpoint85)
  | (typeof enterpriseApiEndpoint86)
  | (typeof enterpriseApiEndpoint87)
  | (typeof enterpriseApiEndpoint88)
  | (typeof enterpriseApiEndpoint89)
  | (typeof enterpriseApiEndpoint90)
  | (typeof enterpriseApiEndpoint91)
  | (typeof enterpriseApiEndpoint92)
  | (typeof enterpriseApiEndpoint93)
  | (typeof enterpriseApiEndpoint94)
  | (typeof enterpriseApiEndpoint95)
  | (typeof enterpriseApiEndpoint96)
  | (typeof enterpriseApiEndpoint97)
  | (typeof enterpriseApiEndpoint98)
  | (typeof enterpriseApiEndpoint99)
  | (typeof enterpriseApiEndpoint100)
  | (typeof enterpriseApiEndpoint101)
  | (typeof enterpriseApiEndpoint102)
  | (typeof enterpriseApiEndpoint103)
  | (typeof enterpriseApiEndpoint104)
  | (typeof enterpriseApiEndpoint105)
  | (typeof enterpriseApiEndpoint106)
  | (typeof enterpriseApiEndpoint107)
  | (typeof enterpriseApiEndpoint108)
  | (typeof enterpriseApiEndpoint109)
  | (typeof enterpriseApiEndpoint110)
  | (typeof enterpriseApiEndpoint111)
  | (typeof enterpriseApiEndpoint112)
  | (typeof enterpriseApiEndpoint113)
  | (typeof enterpriseApiEndpoint114)
  | (typeof enterpriseApiEndpoint115)
  | (typeof enterpriseApiEndpoint116)
  | (typeof enterpriseApiEndpoint117)
  | (typeof enterpriseApiEndpoint118)
  | (typeof enterpriseApiEndpoint119)
  | (typeof enterpriseApiEndpoint120)
  | (typeof enterpriseApiEndpoint121)
  | (typeof enterpriseApiEndpoint122)
  | (typeof enterpriseApiEndpoint123)
  | (typeof enterpriseApiEndpoint124)
  | (typeof enterpriseApiEndpoint125)
  | (typeof enterpriseApiEndpoint126)
  | (typeof enterpriseApiEndpoint127)
  | (typeof enterpriseApiEndpoint128)
  | (typeof enterpriseApiEndpoint129)
  | (typeof enterpriseApiEndpoint130)
  | (typeof enterpriseApiEndpoint131)
  | (typeof enterpriseApiEndpoint132)
  | (typeof enterpriseApiEndpoint133)
  | (typeof enterpriseApiEndpoint134)
  | (typeof enterpriseApiEndpoint135)
  | (typeof enterpriseApiEndpoint136)
  | (typeof enterpriseApiEndpoint137)
  | (typeof enterpriseApiEndpoint138)
  | (typeof enterpriseApiEndpoint139)
  | (typeof enterpriseApiEndpoint140)
  | (typeof enterpriseApiEndpoint141)
  | (typeof enterpriseApiEndpoint142)
  | (typeof enterpriseApiEndpoint143)
  | (typeof enterpriseApiEndpoint144)
  | (typeof enterpriseApiEndpoint145)
  | (typeof enterpriseApiEndpoint146)
  | (typeof enterpriseApiEndpoint147)
  | (typeof enterpriseApiEndpoint148)
  | (typeof enterpriseApiEndpoint149)
  | (typeof enterpriseApiEndpoint150)
  | (typeof enterpriseApiEndpoint151)
  | (typeof enterpriseApiEndpoint152)
  | (typeof enterpriseApiEndpoint153)
  | (typeof enterpriseApiEndpoint154)
  | (typeof enterpriseApiEndpoint155)
  | (typeof enterpriseApiEndpoint156)
  | (typeof enterpriseApiEndpoint157)
  | (typeof enterpriseApiEndpoint158)
  | (typeof enterpriseApiEndpoint159)
  | (typeof enterpriseApiEndpoint160)
  | (typeof enterpriseApiEndpoint161)
  | (typeof enterpriseApiEndpoint162)
  | (typeof enterpriseApiEndpoint163)
  | (typeof enterpriseApiEndpoint164)
  | (typeof enterpriseApiEndpoint165)
  | (typeof enterpriseApiEndpoint166)
  | (typeof enterpriseApiEndpoint167)
  | (typeof enterpriseApiEndpoint168)
  | (typeof enterpriseApiEndpoint169)
  | (typeof enterpriseApiEndpoint170)
  | (typeof enterpriseApiEndpoint171)
  | (typeof enterpriseApiEndpoint172)
  | (typeof enterpriseApiEndpoint173)
  | (typeof enterpriseApiEndpoint174)
  | (typeof enterpriseApiEndpoint175)
  | (typeof enterpriseApiEndpoint176)
  | (typeof enterpriseApiEndpoint177);

const enterpriseApiBase: HttpApiGroup.HttpApiGroup<
  "EnterpriseApi",
  EnterpriseApiEndpoints
> = HttpApiGroup.make("EnterpriseApi")
  .add(enterpriseApiEndpoint1)
  .add(enterpriseApiEndpoint2)
  .add(enterpriseApiEndpoint3)
  .add(enterpriseApiEndpoint4)
  .add(enterpriseApiEndpoint5)
  .add(enterpriseApiEndpoint6)
  .add(enterpriseApiEndpoint7)
  .add(enterpriseApiEndpoint8)
  .add(enterpriseApiEndpoint9)
  .add(enterpriseApiEndpoint10)
  .add(enterpriseApiEndpoint11)
  .add(enterpriseApiEndpoint12)
  .add(enterpriseApiEndpoint13)
  .add(enterpriseApiEndpoint14)
  .add(enterpriseApiEndpoint15)
  .add(enterpriseApiEndpoint16)
  .add(enterpriseApiEndpoint17)
  .add(enterpriseApiEndpoint18)
  .add(enterpriseApiEndpoint19)
  .add(enterpriseApiEndpoint20)
  .add(enterpriseApiEndpoint21)
  .add(enterpriseApiEndpoint22)
  .add(enterpriseApiEndpoint23)
  .add(enterpriseApiEndpoint24)
  .add(enterpriseApiEndpoint25)
  .add(enterpriseApiEndpoint26)
  .add(enterpriseApiEndpoint27)
  .add(enterpriseApiEndpoint28)
  .add(enterpriseApiEndpoint29)
  .add(enterpriseApiEndpoint30)
  .add(enterpriseApiEndpoint31)
  .add(enterpriseApiEndpoint32)
  .add(enterpriseApiEndpoint33)
  .add(enterpriseApiEndpoint34)
  .add(enterpriseApiEndpoint35)
  .add(enterpriseApiEndpoint36)
  .add(enterpriseApiEndpoint37)
  .add(enterpriseApiEndpoint38)
  .add(enterpriseApiEndpoint39)
  .add(enterpriseApiEndpoint40)
  .add(enterpriseApiEndpoint41)
  .add(enterpriseApiEndpoint42)
  .add(enterpriseApiEndpoint43)
  .add(enterpriseApiEndpoint44)
  .add(enterpriseApiEndpoint45)
  .add(enterpriseApiEndpoint46)
  .add(enterpriseApiEndpoint47)
  .add(enterpriseApiEndpoint48)
  .add(enterpriseApiEndpoint49)
  .add(enterpriseApiEndpoint50)
  .add(enterpriseApiEndpoint51)
  .add(enterpriseApiEndpoint52)
  .add(enterpriseApiEndpoint53)
  .add(enterpriseApiEndpoint54)
  .add(enterpriseApiEndpoint55)
  .add(enterpriseApiEndpoint56)
  .add(enterpriseApiEndpoint57)
  .add(enterpriseApiEndpoint58)
  .add(enterpriseApiEndpoint59)
  .add(enterpriseApiEndpoint60)
  .add(enterpriseApiEndpoint61)
  .add(enterpriseApiEndpoint62)
  .add(enterpriseApiEndpoint63)
  .add(enterpriseApiEndpoint64)
  .add(enterpriseApiEndpoint65)
  .add(enterpriseApiEndpoint66)
  .add(enterpriseApiEndpoint67)
  .add(enterpriseApiEndpoint68)
  .add(enterpriseApiEndpoint69)
  .add(enterpriseApiEndpoint70)
  .add(enterpriseApiEndpoint71)
  .add(enterpriseApiEndpoint72)
  .add(enterpriseApiEndpoint73)
  .add(enterpriseApiEndpoint74)
  .add(enterpriseApiEndpoint75)
  .add(enterpriseApiEndpoint76)
  .add(enterpriseApiEndpoint77)
  .add(enterpriseApiEndpoint78)
  .add(enterpriseApiEndpoint79)
  .add(enterpriseApiEndpoint80)
  .add(enterpriseApiEndpoint81)
  .add(enterpriseApiEndpoint82)
  .add(enterpriseApiEndpoint83)
  .add(enterpriseApiEndpoint84)
  .add(enterpriseApiEndpoint85)
  .add(enterpriseApiEndpoint86)
  .add(enterpriseApiEndpoint87)
  .add(enterpriseApiEndpoint88)
  .add(enterpriseApiEndpoint89)
  .add(enterpriseApiEndpoint90)
  .add(enterpriseApiEndpoint91)
  .add(enterpriseApiEndpoint92)
  .add(enterpriseApiEndpoint93)
  .add(enterpriseApiEndpoint94)
  .add(enterpriseApiEndpoint95)
  .add(enterpriseApiEndpoint96)
  .add(enterpriseApiEndpoint97)
  .add(enterpriseApiEndpoint98)
  .add(enterpriseApiEndpoint99)
  .add(enterpriseApiEndpoint100)
  .add(enterpriseApiEndpoint101)
  .add(enterpriseApiEndpoint102)
  .add(enterpriseApiEndpoint103)
  .add(enterpriseApiEndpoint104)
  .add(enterpriseApiEndpoint105)
  .add(enterpriseApiEndpoint106)
  .add(enterpriseApiEndpoint107)
  .add(enterpriseApiEndpoint108)
  .add(enterpriseApiEndpoint109)
  .add(enterpriseApiEndpoint110)
  .add(enterpriseApiEndpoint111)
  .add(enterpriseApiEndpoint112)
  .add(enterpriseApiEndpoint113)
  .add(enterpriseApiEndpoint114)
  .add(enterpriseApiEndpoint115)
  .add(enterpriseApiEndpoint116)
  .add(enterpriseApiEndpoint117)
  .add(enterpriseApiEndpoint118)
  .add(enterpriseApiEndpoint119)
  .add(enterpriseApiEndpoint120)
  .add(enterpriseApiEndpoint121)
  .add(enterpriseApiEndpoint122)
  .add(enterpriseApiEndpoint123)
  .add(enterpriseApiEndpoint124)
  .add(enterpriseApiEndpoint125)
  .add(enterpriseApiEndpoint126)
  .add(enterpriseApiEndpoint127)
  .add(enterpriseApiEndpoint128)
  .add(enterpriseApiEndpoint129)
  .add(enterpriseApiEndpoint130)
  .add(enterpriseApiEndpoint131)
  .add(enterpriseApiEndpoint132)
  .add(enterpriseApiEndpoint133)
  .add(enterpriseApiEndpoint134)
  .add(enterpriseApiEndpoint135)
  .add(enterpriseApiEndpoint136)
  .add(enterpriseApiEndpoint137)
  .add(enterpriseApiEndpoint138)
  .add(enterpriseApiEndpoint139)
  .add(enterpriseApiEndpoint140)
  .add(enterpriseApiEndpoint141)
  .add(enterpriseApiEndpoint142)
  .add(enterpriseApiEndpoint143)
  .add(enterpriseApiEndpoint144)
  .add(enterpriseApiEndpoint145)
  .add(enterpriseApiEndpoint146)
  .add(enterpriseApiEndpoint147)
  .add(enterpriseApiEndpoint148)
  .add(enterpriseApiEndpoint149)
  .add(enterpriseApiEndpoint150)
  .add(enterpriseApiEndpoint151)
  .add(enterpriseApiEndpoint152)
  .add(enterpriseApiEndpoint153)
  .add(enterpriseApiEndpoint154)
  .add(enterpriseApiEndpoint155)
  .add(enterpriseApiEndpoint156)
  .add(enterpriseApiEndpoint157)
  .add(enterpriseApiEndpoint158)
  .add(enterpriseApiEndpoint159)
  .add(enterpriseApiEndpoint160)
  .add(enterpriseApiEndpoint161)
  .add(enterpriseApiEndpoint162)
  .add(enterpriseApiEndpoint163)
  .add(enterpriseApiEndpoint164)
  .add(enterpriseApiEndpoint165)
  .add(enterpriseApiEndpoint166)
  .add(enterpriseApiEndpoint167)
  .add(enterpriseApiEndpoint168)
  .add(enterpriseApiEndpoint169)
  .add(enterpriseApiEndpoint170)
  .add(enterpriseApiEndpoint171)
  .add(enterpriseApiEndpoint172)
  .add(enterpriseApiEndpoint173)
  .add(enterpriseApiEndpoint174)
  .add(enterpriseApiEndpoint175)
  .add(enterpriseApiEndpoint176)
  .add(enterpriseApiEndpoint177)
  .annotateMerge(
    OpenApi.annotations({
      title: "Mattrax Enterprise API",
      description: "Organization-scoped Mattrax management API.",
    }),
  );

export const enterpriseApi: HttpApiGroup.AddPrefix<typeof enterpriseApiBase, "/api"> =
  enterpriseApiBase.prefix("/api");

/**
 * Public Automated Device Enrollment endpoints.
 *
 * Kept in a small top-level group: Setup Assistant calls them without an
 * Authorization header, and the main group is already at the declaration
 * emitter's size limit.
 */
