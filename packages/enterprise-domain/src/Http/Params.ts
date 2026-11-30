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
  EnrollmentId,
  FleetMigrationId,
  GroupId,
  InstallerId,
  InvitationId,
  MigrationEntryId,
  PolicyId,
  PreRegistrationId,
  ReportId,
  RequestId,
  RestrictedSoftwareId,
  RoleId,
  ScopeTagId,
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

/**
 * Route segments are not validated here.
 *
 * The wire accepts legacy and test ids that do not carry the entity prefix, so
 * every param decodes as a plain string and only its *type* is narrowed to the
 * entity's nominal id. A handler that needs the prefix to be trustworthy calls
 * the factory's `is`/`fromParam` at the boundary. Narrowing here still catches
 * the important mistake: passing `:tenantId` where a device id is expected.
 */
const param = <S extends Schema.Schema<unknown>>(_schema: S): S =>
  // oxlint-disable-next-line quality/no-chained-type-assertions -- Route params decode as plain strings; this only restores the nominal type.
  Schema.String as unknown as S;

export const IdParam = { id: param(EnrollmentId.schema) };

export const TenantParam = { tenantId: param(TenantId.schema) };

export const TenantIdParam = { tenantId: param(TenantId.schema), id: Schema.String };

export const TenantDeviceParam = {
  tenantId: param(TenantId.schema),
  id: param(DeviceId.schema),
};

export const TenantGroupParam = {
  tenantId: param(TenantId.schema),
  id: param(GroupId.schema),
};

export const TenantPolicyParam = {
  tenantId: param(TenantId.schema),
  id: param(PolicyId.schema),
};

export const TenantApplicationParam = {
  tenantId: param(TenantId.schema),
  id: param(ApplicationId.schema),
};

export const TenantScriptParam = {
  tenantId: param(TenantId.schema),
  id: param(ScriptId.schema),
};

export const TenantRestrictedSoftwareParam = {
  tenantId: param(TenantId.schema),
  id: param(RestrictedSoftwareId.schema),
};

export const TenantBackupParam = {
  tenantId: param(TenantId.schema),
  id: param(BackupId.schema),
};

export const TenantDirectoryUserParam = {
  tenantId: param(TenantId.schema),
  id: param(UserId.schema),
};

export const TenantHandoverParam = {
  tenantId: param(TenantId.schema),
  archiveId: param(ArchiveId.schema),
};

/** One Windows diagnostic archive under a device. */
export const TenantDiagnosticsParam = {
  tenantId: param(TenantId.schema),
  id: param(DeviceId.schema),
  archiveId: Schema.String,
};

/** One escrowed BitLocker key under a device. */
export const TenantBitlockerKeyParam = {
  tenantId: param(TenantId.schema),
  id: param(DeviceId.schema),
  keyId: Schema.String,
};

export const TenantInvitationParam = {
  tenantId: param(TenantId.schema),
  invitationId: param(InvitationId.schema),
};

export const TenantAccountParam = {
  tenantId: param(TenantId.schema),
  accountId: param(AccountId.schema),
};

export const AccountParam = { accountId: param(AccountId.schema) };

export const TenantScopeTagParam = {
  tenantId: param(TenantId.schema),
  tagId: param(ScopeTagId.schema),
};

export const TenantSerialParam = {
  tenantId: param(TenantId.schema),
  serial: Schema.String,
};

export const TenantAdamIdParam = {
  tenantId: param(TenantId.schema),
  adamId: Schema.String,
};

export const TenantApplicationDownloadParam = {
  tenantId: param(TenantId.schema),
  id: param(ApplicationId.schema),
  sha256: Schema.String,
};

export const TenantApplicationInstallerParam = {
  tenantId: param(TenantId.schema),
  id: param(ApplicationId.schema),
  installerId: param(InstallerId.schema),
};

export const TenantApplicationInstallerDownloadParam = {
  tenantId: param(TenantId.schema),
  id: param(ApplicationId.schema),
  installerId: param(InstallerId.schema),
  sha256: Schema.String,
};

export const TenantPolicyApplicationParam = {
  tenantId: param(TenantId.schema),
  id: param(PolicyId.schema),
  sha256: Schema.String,
};

export const TenantDeploymentParam = {
  tenantId: param(TenantId.schema),
  id: param(PolicyId.schema),
  deploymentId: param(DeploymentId.schema),
};

export const TenantGroupIdParam = {
  tenantId: param(TenantId.schema),
  groupId: param(GroupId.schema),
};

export const TenantPolicyVersionParam = {
  tenantId: param(TenantId.schema),
  id: param(PolicyId.schema),
  version: Schema.String,
};

export const TenantUserParam = {
  tenantId: param(TenantId.schema),
  userId: param(UserId.schema),
};

export const TenantPreRegistrationParam = {
  tenantId: param(TenantId.schema),
  id: param(PreRegistrationId.schema),
};

/** A user channel is addressed by the device plus Apple's opaque user id. */
export const TenantDeviceUserParam = {
  tenantId: param(TenantId.schema),
  id: Schema.String,
  userId: Schema.String,
};

export const TenantAttributeParam = {
  tenantId: param(TenantId.schema),
  attributeId: param(AttributeId.schema),
};

/** One attribute's value on one device (device id is `:id`). */
export const TenantDeviceAttributeParam = {
  tenantId: param(TenantId.schema),
  id: param(DeviceId.schema),
  attributeId: param(AttributeId.schema),
};

export const TenantWebhookParam = {
  tenantId: param(TenantId.schema),
  webhookId: param(WebhookId.schema),
};

export const TenantWebhookDeliveryParam = {
  tenantId: param(TenantId.schema),
  webhookId: param(WebhookId.schema),
  deliveryId: param(WebhookDeliveryId.schema),
};

export const TenantAutopilotDeviceParam = {
  tenantId: param(TenantId.schema),
  serial: Schema.String,
};

export const TenantAutopilotProfileParam = {
  tenantId: param(TenantId.schema),
  profileId: Schema.String,
};

export const TenantMigrationParam = {
  tenantId: param(TenantId.schema),
  migrationId: param(FleetMigrationId.schema),
};

export const TenantMigrationEntryParam = {
  tenantId: param(TenantId.schema),
  migrationId: param(FleetMigrationId.schema),
  entryId: param(MigrationEntryId.schema),
};

export const TenantDeviceViewParam = {
  tenantId: param(TenantId.schema),
  viewId: param(ViewId.schema),
};

export const TenantDashboardParam = {
  tenantId: param(TenantId.schema),
  dashboardId: param(DashboardId.schema),
};

export const TenantDashboardWidgetParam = {
  tenantId: param(TenantId.schema),
  dashboardId: param(DashboardId.schema),
  widgetId: param(WidgetId.schema),
};

export const TenantDashboardReportParam = {
  tenantId: param(TenantId.schema),
  dashboardId: param(DashboardId.schema),
  reportId: param(ReportId.schema),
};

export const TenantRoleParam = {
  tenantId: param(TenantId.schema),
  roleId: param(RoleId.schema),
};

export const TenantApprovalParam = {
  tenantId: param(TenantId.schema),
  approvalId: param(RequestId.schema),
};

export const TenantApprovalPolicyParam = {
  tenantId: param(TenantId.schema),
  policyId: param(PolicyId.schema),
};

/** The SCIM token is issued by Mattrax and always carries its prefix. */
export const TenantTokenParam = {
  tenantId: param(TenantId.schema),
  tokenId: param(TokenId.schema),
};

export const McpConnectionParam = { connectionId: Schema.String };

export const ApiTokenParam = { tokenId: Schema.String };
