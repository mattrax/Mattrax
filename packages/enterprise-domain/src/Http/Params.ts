import { AppleUserActionName } from "../deviceActions.js";
import {
  AccountId,
  ApplicationId,
  BackupId,
  ArchiveId,
  AttributeId,
  DashboardId,
  DeploymentId,
  DeviceId,
  FleetMigrationId,
  GroupId,
  InstallerId,
  InvitationId,
  JobId,
  MigrationEntryId,
  PatchPolicyId,
  PolicyId,
  PreRegistrationId,
  ReportId,
  RequestId,
  RestrictedSoftwareId,
  SecurityProviderId,
  RoleId,
  ScriptId,
  TenantId,
  TokenId,
  UserId,
  ViewId,
  WebhookDeliveryId,
  WebhookId,
  WidgetId,
} from "@mattrax/crypto";
import { Schema } from "effect";

export { AppleUserActionName };

export const IdParam = { id: Schema.String };

/** Tenant path parameters, named so declaration emit references one shape. */
export type TenantParamsSchema = Schema.Struct<{ readonly tenantId: typeof TenantId.schema }>;

export const TenantParam: TenantParamsSchema = Schema.Struct({ tenantId: TenantId.schema });

/**
 * The end-user portal addresses its tenant by slug, not by the member-scoped
 * tenant id: the visitor may not be a member and only knows the published URL.
 * The API resolves it tenant-scoped exactly like an id.
 */
export const TenantSlugParam = { tenantSlug: Schema.String };

export const TenantSlugApplicationParam = {
  tenantSlug: Schema.String,
  id: ApplicationId.schema,
};

export const TenantSlugScriptParam = {
  tenantSlug: Schema.String,
  id: ScriptId.schema,
};

export const TenantSlugApprovalParam = {
  tenantSlug: Schema.String,
  approvalId: Schema.String,
};

export const TenantJobParam = {
  tenantId: TenantId.schema,
  jobId: JobId.schema,
};

export const TenantDeviceParam = {
  tenantId: TenantId.schema,
  id: DeviceId.schema,
};

export const TenantGroupParam = {
  tenantId: TenantId.schema,
  id: GroupId.schema,
};

export const TenantPolicyParam = {
  tenantId: TenantId.schema,
  id: PolicyId.schema,
};

export const TenantApplicationParam = {
  tenantId: TenantId.schema,
  id: ApplicationId.schema,
};

export const TenantScriptParam = {
  tenantId: TenantId.schema,
  id: ScriptId.schema,
};

export const TenantPatchPolicyParam = {
  tenantId: TenantId.schema,
  id: PatchPolicyId.schema,
};

export const TenantRestrictedSoftwareParam = {
  tenantId: TenantId.schema,
  id: RestrictedSoftwareId.schema,
};

export const TenantSecurityProviderParam = {
  tenantId: TenantId.schema,
  providerId: SecurityProviderId.schema,
};

export const TenantBackupParam = {
  tenantId: TenantId.schema,
  id: BackupId.schema,
};

export const TenantDirectoryUserParam = {
  tenantId: TenantId.schema,
  id: UserId.schema,
};

export const TenantHandoverParam = {
  tenantId: TenantId.schema,
  archiveId: ArchiveId.schema,
};

/** One Windows diagnostic archive under a device. */
export const TenantDiagnosticsParam = {
  tenantId: TenantId.schema,
  id: DeviceId.schema,
  archiveId: Schema.String,
};

/** One escrowed BitLocker key under a device. */
export const TenantBitlockerKeyParam = {
  tenantId: TenantId.schema,
  id: DeviceId.schema,
  keyId: Schema.String,
};

export const TenantInvitationParam = {
  tenantId: TenantId.schema,
  invitationId: InvitationId.schema,
};

export const TenantAccountParam = {
  tenantId: TenantId.schema,
  accountId: AccountId.schema,
};

export const AccountParam = { accountId: AccountId.schema };

export const TenantSerialParam = {
  tenantId: TenantId.schema,
  serial: Schema.String,
};

export const TenantAdamIdParam = {
  tenantId: TenantId.schema,
  adamId: Schema.String,
};

export const TenantApplicationDownloadParam = {
  tenantId: TenantId.schema,
  id: ApplicationId.schema,
  sha256: Schema.String,
};

export const TenantApplicationInstallerParam = {
  tenantId: TenantId.schema,
  id: ApplicationId.schema,
  installerId: InstallerId.schema,
};

export const TenantApplicationInstallerDownloadParam = {
  tenantId: TenantId.schema,
  id: ApplicationId.schema,
  installerId: InstallerId.schema,
  sha256: Schema.String,
};

export const TenantPolicyApplicationParam = {
  tenantId: TenantId.schema,
  id: PolicyId.schema,
  sha256: Schema.String,
};

export const TenantDeploymentParam = {
  tenantId: TenantId.schema,
  id: PolicyId.schema,
  deploymentId: DeploymentId.schema,
};

export const TenantGroupIdParam = {
  tenantId: TenantId.schema,
  groupId: GroupId.schema,
};

export const TenantPolicyVersionParam = {
  tenantId: TenantId.schema,
  id: PolicyId.schema,
  version: Schema.String,
};

export const TenantUserParam = {
  tenantId: TenantId.schema,
  userId: UserId.schema,
};

export const TenantPreRegistrationParam = {
  tenantId: TenantId.schema,
  id: PreRegistrationId.schema,
};

/** A user channel is addressed by the device plus Apple's opaque user id. */
export const TenantDeviceUserParam = {
  tenantId: TenantId.schema,
  id: DeviceId.schema,
  /** Apple's opaque platform user id, not a Mattrax UserId. */
  userId: Schema.String,
};

export const TenantAttributeParam = {
  tenantId: TenantId.schema,
  attributeId: AttributeId.schema,
};

/** One attribute's value on one device (device id is `:id`). */
export const TenantDeviceAttributeParam = {
  tenantId: TenantId.schema,
  id: DeviceId.schema,
  attributeId: AttributeId.schema,
};

export const TenantWebhookParam = {
  tenantId: TenantId.schema,
  webhookId: WebhookId.schema,
};

export const TenantWebhookDeliveryParam = {
  tenantId: TenantId.schema,
  webhookId: WebhookId.schema,
  deliveryId: WebhookDeliveryId.schema,
};

export const TenantAutopilotDeviceParam = {
  tenantId: TenantId.schema,
  serial: Schema.String,
};

export const TenantAutopilotProfileParam = {
  tenantId: TenantId.schema,
  profileId: Schema.String,
};

export const TenantMigrationParam = {
  tenantId: TenantId.schema,
  migrationId: FleetMigrationId.schema,
};

export const TenantMigrationEntryParam = {
  tenantId: TenantId.schema,
  migrationId: FleetMigrationId.schema,
  entryId: MigrationEntryId.schema,
};

export const TenantDeviceViewParam = {
  tenantId: TenantId.schema,
  viewId: ViewId.schema,
};

export const TenantDashboardParam = {
  tenantId: TenantId.schema,
  dashboardId: DashboardId.schema,
};

export const TenantDashboardWidgetParam = {
  tenantId: TenantId.schema,
  dashboardId: DashboardId.schema,
  widgetId: WidgetId.schema,
};

export const TenantDashboardReportParam = {
  tenantId: TenantId.schema,
  dashboardId: DashboardId.schema,
  reportId: ReportId.schema,
};

export const TenantRoleParam = {
  tenantId: TenantId.schema,
  roleId: RoleId.schema,
};

export const TenantApprovalParam = {
  tenantId: TenantId.schema,
  approvalId: RequestId.schema,
};

export const TenantApprovalPolicyParam = {
  tenantId: TenantId.schema,
  policyId: PolicyId.schema,
};

/** The SCIM token is issued by Mattrax and always carries its prefix. */
export const TenantTokenParam = {
  tenantId: TenantId.schema,
  tokenId: TokenId.schema,
};

/** OAuth/MCP connection ids are auth-issued opaque UUIDs, not `cn_` values. */
export const McpConnectionParam = { connectionId: Schema.String };

export const ApiTokenParam = { tokenId: Schema.String };
