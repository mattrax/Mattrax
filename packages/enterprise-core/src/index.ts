export * as schema from "./schema.ts";

export type { RestrictedSoftwareProfileState, TenantDeletionStep } from "./schema.ts";

export {
  AuthPersistenceConfig,
  authCredentials,
  authIdentifiers,
  authPasskeyCredentials,
  authPasskeyFlows,
  authPending,
  authRequirement,
  authRequirementForSubject,
  authSchema,
  authSessions,
  authStorage,
  authTotpFactors,
  hasMfaFactor,
  passkeyRegistrationMapping,
  totpMapping,
} from "./schema.ts";

export { Db, type EnterpriseDb } from "./db.ts";

export { isUniqueViolationForConstraint } from "./sqlErrors.ts";

export { assertTenantOwnsIds, type TenantOwnedTable } from "./tenantOwnership.ts";

export {
  defaultSecuritySettings,
  listSecurityEventsForDevice,
  loadSecurityAgent,
  loadSecurityAgentProducts,
  loadSecurityProviders,
  loadSecuritySettings,
  markSecurityAgentNotified,
  markSecurityEventNotified,
  pendingSecurityEvents,
  pendingUnhealthyAgents,
  pruneSecurityEventsForOrganization,
  recordSecurityReport,
  securitySettingsInfo,
} from "./endpointSecurity.ts";

export {
  markAndroidRestrictedSoftwarePolicyDelivered,
  recordRestrictedSoftwareEnforcement,
  reconcileRestrictedSoftwareForDevice,
  reconcileRestrictedSoftwareForOrganization,
  resolveRestrictedSoftwareForDevice,
  restrictedSoftwareDeviceIds,
  type ResolvedRestrictedSoftwareRule,
} from "./restrictedSoftware.ts";

export { loadPatchDeviceStates, type PatchDeviceState } from "./patchPolicies.ts";

export {
  MAX_DEVICE_APPLICATIONS,
  clearDeviceApplications,
  deviceApplicationIds,
  reconcileApplicationUninstalls,
  recordApplicationInstall,
  recordApplicationInstalls,
  replaceDeviceApplications,
  type DeviceApplicationRecord,
} from "./deviceApplications.ts";

export {
  WINDOWS_FAILURE_DETAIL_LIMIT,
  WINDOWS_FAILURE_MESSAGE_LIMIT,
  WINDOWS_FAILURE_RETENTION_DAYS,
  boundWindowsDeviceIdentifier,
  countWindowsFailures,
  describeWindowsFailure,
  listWindowsFailuresForDevice,
  listWindowsFailuresForOrganization,
  pruneWindowsFailures,
  recordWindowsFailure,
  type WindowsFailureInput,
  type WindowsFailurePhase,
  type WindowsFailureRow,
} from "./windowsFailures.ts";

export {
  R2,
  R2_IMMUTABLE_CACHE_CONTROL,
  R2_PRIVATE_CACHE_CONTROL,
  toR2Error,
  type R2Error,
  type R2Bucket,
  type R2GetOptions,
  type R2HttpMetadata,
  type R2ListOptions,
  type R2Object,
  type R2ObjectBody,
  type R2Objects,
  type R2PutOptions,
  type R2PutValue,
} from "./r2.ts";

export { Env } from "./env.ts";

export {
  countOrganizationDevices,
  deviceLimitForOrganization,
  ownedTenantIds,
  planForOrganization,
  tenantLimitForAccount,
  type DeviceLimitStatus,
  type PlanResolutionInput,
  type TenantLimitStatus,
} from "./planLimits.ts";

export type { PlanLimit, PlanLimits, PlanLimitsConfig } from "./planLimitsConfig.ts";
export {
  DEFAULT_PLAN_NAME,
  UNLIMITED_PLAN_LIMITS,
  parsePlanLimits,
  planLimitsFor,
} from "./planLimitsConfig.ts";

export {
  billableDeviceCount,
  billingUsageForOrganization,
  deploymentUsage,
} from "./billingUsage.ts";

export {
  DEPLOYMENT_IDENTITY_ROW_ID,
  DeploymentIdentityError,
  ensureDeploymentIdentity,
  generateDeploymentIdentity,
  loadDeploymentIdentityRow,
  openDeploymentIdentityPrivateKey,
  rotateDeploymentIdentity,
  type DeploymentIdentityPublic,
  type DeploymentIdentityRow,
  type DeploymentIdentityRuntime,
} from "./deploymentIdentity.ts";
