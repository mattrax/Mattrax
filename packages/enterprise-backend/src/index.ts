export {
  createSecurityProvider,
  deleteSecurityProvider,
  deviceSecurity,
  getSecuritySettings,
  ingestSecurityWebhook,
  listSecurityEvents,
  notifySecuritySignals,
  securityAgentInfoFor,
  securityOverview,
  securityProviderInfo,
  updateSecurityProvider,
  updateSecuritySettings,
} from "./Security/endpointSecurity.ts";

export type { SecurityIngestOutcome } from "./Security/endpointSecurity.ts";

export { securityThreatEmail, securityAgentUnhealthyEmail } from "./Mail/securityEmail.ts";

export {
  CATALOGUE_RELEASE_FETCH_TIMEOUT_MS,
  CATALOGUE_RELEASE_MAX_CASK_BYTES,
  CATALOGUE_RELEASE_MAX_LABEL_BYTES,
  applyCatalogueReleaseRefresh,
  loadCatalogueReleases,
  refreshCatalogueReleases,
  selectCatalogueRelease,
} from "./Catalogue/releases.ts";

export type {
  CatalogueReleaseFeedState,
  CatalogueReleaseLoad,
  CatalogueReleaseRecord,
  CatalogueReleaseRefreshFailure,
  CatalogueReleaseRefreshInput,
  CatalogueReleaseRefreshResult,
  CatalogueReleaseView,
} from "./Catalogue/releases.ts";

export { billingEntitlementRoutes } from "./billingEntitlement.ts";
export type { BillingEntitlementConfig } from "./billingEntitlement.ts";

export {
  WEBHOOK_DELIVERY_PAGE_DEFAULT,
  WEBHOOK_DELIVERY_PAGE_MAX,
  listWebhookDeliveries,
  loadWebhookDelivery,
  normalizeWebhookDeliveryQuery,
  webhookDeliveryDetail,
  webhookDeliveryInfo,
} from "./Webhook/webhookDeliveries.ts";

export type {
  ListWebhookDeliveriesInput,
  LoadWebhookDeliveryInput,
  NormalizedWebhookDeliveryQuery,
} from "./Webhook/webhookDeliveries.ts";

export {
  AUDIT_EXPORT_MAX_ROWS,
  AUDIT_SEARCH_DEFAULT_LIMIT,
  AUDIT_SEARCH_MAX_LIMIT,
  SYSTEM_AUDIT_ACTOR,
  auditCsv,
  auditJson,
  auditOrder,
  auditWhere,
  decodeAuditCursor,
  encodeAuditCursor,
  encodeAuditOffsetCursor,
  escapeLike,
  normalizeAuditSearchQuery,
} from "./Account/auditLog.ts";

export type {
  AuditCursor,
  AuditExportEntry,
  AuditSearchFilters,
  DecodedAuditCursor,
} from "./Account/auditLog.ts";

export {
  ACCOUNT_AUDIT,
  accountAuditEntry,
  accountAuditOrder,
  accountAuditWhere,
  clientAddress,
  clientDescriptor,
  hashClientAddress,
  parseUserAgent,
  recordAccountAudit,
} from "./Account/accountAudit.ts";

export type {
  AccountAuditAction,
  AccountAuditInput,
  ClientDescriptor,
} from "./Account/accountAudit.ts";

export {
  LOGIN_ATTEMPT_FAILURES,
  LOGIN_ATTEMPT_FACTORS,
  LOGIN_ATTEMPT_LIST_LIMIT,
  LOGIN_ATTEMPT_METHODS,
  LOGIN_ATTEMPT_PRUNE_BATCH,
  LOGIN_ATTEMPT_USER_AGENT_LIMIT,
  PENDING_PROOF_COOKIE,
  approximateNetwork,
  decodeLoginAttemptOutcome,
  isObservedSignInPath,
  listLoginAttempts,
  loginAttemptClient,
  loginAttemptEntry,
  loginAttemptFailureFromTag,
  loginAttemptMethodFromAssurance,
  pendingAttemptSubject,
  pendingCredentialDigest,
  pruneLoginAttempts,
  recordLoginAttempt,
  recordObservedLoginAttempt,
  signInFactorForPath,
} from "./Account/loginAttempts.ts";

export type {
  LoginAttemptFactor,
  LoginAttemptFailure,
  LoginAttemptInput,
  LoginAttemptMethod,
  LoginAttemptOutcome,
} from "./Account/loginAttempts.ts";

export {
  RECOVERY_COMPLETION_TTL_MILLIS,
  RECOVERY_EMAIL_UNAVAILABLE_MESSAGE,
  RECOVERY_PROOF_TTL_MILLIS,
  RECOVERY_REQUEST_LIMIT,
  RECOVERY_WINDOW_MILLIS,
  approveAccountRecovery,
  cancelAccountRecovery,
  createRecoveryLimiter,
  makeRecoveryStrategy,
  recoveryApprovalTenant,
  redeemRecoveryToken,
  requestAccountRecovery,
  verifyAccountRecoveryProof,
} from "./Account/recovery.ts";

export type { RecoveryLimiter } from "./Account/recovery.ts";

export {
  listUserSessions,
  captureSessionContext,
  revokeAllUserSessions,
  revokeUserSession,
  SESSION_CONTEXT_REFRESH_MILLIS,
} from "./Account/sessions.ts";

export type { AccountSession } from "./Account/sessions.ts";

export { makeApplePush } from "./Device/push.ts";

export type {
  ApplePush,
  ApplePushBatchOptions,
  ApplePushBatchResult,
  ApplePushOptions,
} from "./Device/push.ts";

// Apple Business Manager and the volume-purchase client are admin/cron-only
// paths. Their runtime exports are not re-exported here: every consumer imports
// them directly (and lazily where that matters), so the barrel does not drag
// them into the startup closure. Types are still re-exported.

export type {
  AbmAccessToken,
  AbmApiCredential,
  AbmApp,
  AbmClient,
  AbmCredential,
  AbmDeviceRow,
  AbmMdmServer,
  AbmOrgDevice,
  AbmTokenUpload,
  AdeProfileToken,
  AppleApiConfig,
  AppleBusinessManagerErrorKind,
  AppleBusinessManagerInfo,
  AppleBusinessManagerRow,
  LegacyDepCredential,
} from "@mattrax/apple-business-manager";

export type {
  DeviceVppAssignmentRow,
  ScheduledVppSyncResult,
  VppApiConfig,
  VppAsset,
  VppAssetRow,
  VppAssignment,
  VppClient,
  VppContentToken,
  VppErrorKind,
  VppInfo,
  VppTokenRow,
} from "@mattrax/apple-business-manager";

// Persistence adapters for the ABM/VPP ports. They depend on the tenant schema,
// not on the vendor clients, so exporting them does not pull Apple HTTP into
// the startup closure.
export { makeAbmStore } from "./Apple/abmStore.ts";
export { makeVppStore } from "./Apple/vppStore.ts";
export { makeAsmStore } from "./Apple/asmStore.ts";
export { applyAsmRoster, bindAsmSharedIpadChannels } from "./Apple/asmRoster.ts";
export type { AsmRosterApplyResult } from "./Apple/asmRoster.ts";
export type {
  AsmApiCredential,
  AsmApiTokenUpload,
  AsmCredential,
  AsmDeviceRow,
  AsmDirectoryClass,
  AsmDirectoryUser,
  AsmRosterCredential,
  AsmRosterMapping,
  AsmRosterSnapshot,
  AsmRosterTokenUpload,
  AsmSharedIpadSettings,
  AsmStatus,
} from "@mattrax/apple-business-manager";

export {
  SCRIPT_EXECUTION_SWEEP_LIMIT,
  createScript,
  deleteScript,
  expireScriptExecutions,
  getScriptAssignments,
  getScriptDetail,
  getScriptSettings,
  listScriptExecutions,
  listScripts,
  patchScriptAssignments,
  recordScriptAgentResult,
  queueScriptRun,
  runScript,
  scriptAgentSync,
  scriptAssignedDeviceIds,
  scriptDeliveryDeviceIdsForTenant,
  scriptDigest,
  scriptExecutionRetentionCutoff,
  scriptExecutionIsDeliverable,
  sha256Hex,
  sweepScriptExecutions,
  updateScript,
} from "./Policy/scripts.ts";

export type {
  AssignmentPatchResult,
  ScriptResultIngestion,
  ScriptSweepResult,
} from "./Policy/scripts.ts";

export {
  createPatchPolicy,
  deletePatchPolicy,
  devicePatchStatus,
  getPatchPolicyDetail,
  listPatchPolicies,
  markPatchUpdatesSkipped,
  queuePatchPolicyUpdates,
  updatePatchPolicy,
} from "./Policy/patchPolicy.ts";

export {
  createRestrictedSoftware,
  deleteRestrictedSoftware,
  deviceRestrictedSoftware,
  getRestrictedSoftwareDetail,
  listRestrictedSoftware,
  listRestrictedSoftwareViolations,
  patchRestrictedSoftwareAssignments,
  updateRestrictedSoftware,
} from "./Policy/restrictedSoftware.ts";

export {
  ANDROID_NOTIFICATION_TYPES,
  ANDROID_PROVISIONING_MODES,
  ANDROID_PUBSUB_RETENTION_DAYS,
  AndroidDeliveryError,
  DEFAULT_ANDROID_POLICY_ID,
  DEFAULT_ANDROID_PROVISIONING_MODE,
  allowPersonalUsageFor,
  androidCommandForAction,
  androidEnterpriseInfo,
  completeAndroidSignup,
  createAndroidEnrollmentToken,
  createAndroidSignup,
  describeAndroidError,
  disconnectAndroidEnterprise,
  handleAndroidPubSub,
  isAndroidConfigured,
  issueAndroidCommand,
  loadAndroidEnterprise,
  pruneAndroidPubSubMessages,
  reconcileAndroidEnterprise,
  refreshAndroidDevice,
  setAndroidEnabled,
  setAndroidProvisioningMode,
  syncAndroidPoliciesForTenant,
  unenrollAndroidDevice,
} from "./Device/android.ts";

export type {
  AndroidDeliveryConfig,
  AndroidDeliveryErrorKind,
  AndroidDisconnectResult,
  AndroidProvisioningMode,
  AndroidReconcileResult,
  AndroidRefreshResult,
  AndroidEnrollmentTokenResult,
  AndroidEnterpriseInfoResult,
  AndroidEnterpriseRow,
  AndroidPubSubResult,
  AndroidServiceAccount,
  AndroidSignupOrganization,
  AndroidSyncResult,
  AndroidUnenrollResult,
} from "./Device/android.ts";

export { makeSsoStrategy } from "./Identity/sso.ts";

export { linkDirectoryUserSso } from "./Identity/linkSsoIdentity.ts";

export type {
  LinkDirectoryUserSsoInput,
  LinkDirectoryUserSsoResult,
} from "./Identity/linkSsoIdentity.ts";

export {
  DIRECTORY_USER_MERGE_ACTION,
  listDirectoryUserMergeCandidates,
  mergeDirectoryUsers,
  previewDirectoryUserMerge,
} from "./Identity/mergeDirectoryUsers.ts";

export type {
  MergeDirectoryUsersInput,
  PreviewDirectoryUserMergeInput,
} from "./Identity/mergeDirectoryUsers.ts";

export { signToken, verifyToken } from "@mattrax/enterprise-tokens";

export {
  signSsrRevision,
  signSsrToken,
  verifySsrRevision,
  verifySsrToken,
  type SignedSsrToken,
  type SignSsrTokenInput,
} from "./Account/ssrToken.ts";

// The cookie names are part of the domain contract; ssrToken.ts consumes them
// without republishing them.
export { SSR_TOKEN_COOKIE, SSR_TOKEN_TTL_MILLIS } from "@mattrax/enterprise-domain";

export {
  DEFAULT_EMAIL_BRAND_COLOR,
  emailButton,
  emailCode,
  emailDocument,
  emailFootnote,
  emailHeading,
  emailIsolate,
  emailParagraph,
  emailTextLink,
  resolveEmailBrand,
} from "./Mail/emailLayout.ts";

export { invitationEmail } from "./Mail/invitationEmail.ts";

export type { InvitationEmail, InvitationEmailInput } from "./Mail/invitationEmail.ts";

export { ownershipTransferEmail } from "./Mail/ownershipTransferEmail.ts";

export type {
  OwnershipTransferEmail,
  OwnershipTransferEmailInput,
} from "./Mail/ownershipTransferEmail.ts";

export { restrictedSoftwareViolationEmail } from "./Mail/restrictedSoftwareEmail.ts";

export type {
  RestrictedSoftwareViolationEmail,
  RestrictedSoftwareViolationEmailInput,
} from "./Mail/restrictedSoftwareEmail.ts";

export {
  RESTRICTED_SOFTWARE_NOTIFICATION_BATCH,
  notifyRestrictedSoftwareViolations,
} from "./Mail/restrictedSoftwareNotifications.ts";

export { onboardingFollowUpEmail, welcomeEmail } from "./Tenant/onboardingEmail.ts";

export type {
  OnboardingEmail,
  OnboardingEmailBranding,
  OnboardingFollowUpEmailInput,
  WelcomeEmailInput,
} from "./Tenant/onboardingEmail.ts";

export {
  DEFAULT_ONBOARDING_REPLY_TO,
  ONBOARDING_EMAIL_FROM,
  ONBOARDING_FOLLOW_UP_AUDIT_ACTION,
  ONBOARDING_SUPPORT_EMAIL,
  runOnboardingEmails,
  runWelcomeEmailSweep,
  sendWelcomeEmailOnce,
  OnboardingEmailWarnings,
} from "./Tenant/onboardingEmails.ts";

export type {
  OnboardingEmailRunResult,
  OnboardingEmailTransport,
  RunOnboardingEmailsOptions,
  SendWelcomeEmailOptions,
  WelcomeEmailOutcome,
  WelcomeEmailSweepOptions,
  WelcomeEmailSweepResult,
} from "./Tenant/onboardingEmails.ts";

export type { EmailReplyTo, EmailTransport, OutboundEmailMessage } from "@mattrax/email";

export {
  DEFAULT_EMAIL_FROM,
  EmailFailure,
  describeEmailFailure,
  formatEmailAddress,
  makeEmailTransport,
  parseEmailSender,
  replyToAddress,
} from "@mattrax/email";

export type { EmailAddress } from "@mattrax/email";

export {
  ACCOUNT_EMAIL_DELIVERY_FAILED_ACTION,
  EMAIL_DELIVERY_FAILED_ACTION,
  EMAIL_OUTBOX_BACKOFF_BASE_MS,
  EMAIL_OUTBOX_CLAIM_STALE_MS,
  EMAIL_OUTBOX_FAILED_RETENTION_MS,
  EMAIL_OUTBOX_MAX_ATTEMPTS,
  EMAIL_OUTBOX_MAX_BACKOFF_MS,
  EMAIL_OUTBOX_SENT_RETENTION_MS,
  EMAIL_OUTBOX_TEMPLATES,
  drainEmailOutbox,
  emailOutboxBackoffMs,
  enqueueEmail,
  enqueueEmailAtomic,
  purgeEmailOutbox,
  sendTransactionalEmail,
} from "./Mail/emailOutbox.ts";

export type {
  DrainEmailOutboxOptions,
  DrainEmailOutboxResult,
  EmailOutboxTemplate,
  EnqueueEmailInput,
  EnqueueEmailOutcome,
  SendTransactionalEmailInput,
  TransactionalEmailOutcome,
} from "./Mail/emailOutbox.ts";

export { settlePendingInvitations } from "@mattrax/enterprise-identity";

export {
  ENTRA_COMPLIANCE_RETRY_BASE_MS,
  ENTRA_COMPLIANCE_RETRY_MAX_MS,
  ENTRA_COMPLIANCE_WEBHOOK_EVENT,
  entraComplianceCounts,
  entraComplianceRetryDelayMs,
  loadEntraComplianceConfig,
  patchEntraComplianceConfig,
  previewTenantEntraCompliance,
  runScheduledEntraCompliance,
  saveEntraComplianceConfig,
  syncTenantEntraCompliance,
} from "./Compliance/entraCompliance.ts";

export type {
  EntraCompliancePreview,
  EntraComplianceSyncOutcome,
  ScheduledEntraComplianceResult,
} from "./Compliance/entraCompliance.ts";

export { makeAuthLive, sessionCookie } from "./Account/auth.ts";

export { makeAppAuth } from "./Account/auth.ts";
export type { AppAuthService } from "./Account/auth.ts";

export type { AuthLiveOptions, AuthLiveServices } from "./Account/auth.ts";

export { makeEnterpriseAuthLive } from "./Identity/enterpriseAuth.ts";

export type { EnterpriseAuthOptions } from "./Identity/enterpriseAuth.ts";

export {
  detectEnrollmentPlatform,
  evaluateEnrollmentAttempt,
  ENROLLMENT_ATTEMPT_OUTCOMES,
  ENROLLMENT_ATTEMPT_PLATFORMS,
} from "./Device/enrollmentAttempts.ts";

export type {
  EnrollmentAttemptEvaluation,
  EnrollmentAttemptOutcome,
  EnrollmentAttemptPlatform,
} from "./Device/enrollmentAttempts.ts";

export {
  ALL_MAINTENANCE_SWEEPS,
  runMaintenance,
  runMaintenanceSweeps,
} from "./Tenant/maintenance.ts";

export {
  CREDENTIAL_ALERT_ACTION,
  loadCredentialAlertRecipients,
  loadTenantAdminRecipients,
  runCredentialAlertSweep,
} from "./Tenant/sweeps/credentialAlerts.ts";

export { VPP_CLIENT_LOAD_FAILED, runVppSyncSweep } from "./Tenant/sweeps/vpp.ts";

export { runAppleInventorySweep } from "./Tenant/sweeps/appleInventory.ts";

export { runArchiveRetentionSweep } from "./Tenant/sweeps/archiveRetention.ts";

export { runAuthSessionSweep } from "./Tenant/sweeps/authSessions.ts";

export { runBillingUsageSweep } from "./Tenant/sweeps/billing.ts";

export { runCommandSweep } from "./Tenant/sweeps/commands.ts";

export { runCredentialIssuanceSweep } from "./Tenant/sweeps/credentialIssuance.ts";

export { runDashboardReportSweep } from "./Tenant/sweeps/dashboardReports.ts";

export { runEmailOutboxSweep } from "./Tenant/sweeps/emailOutbox.ts";

export { runEntraConsentCleanupSweep } from "./Tenant/sweeps/entraConsent.ts";

export { runFleetMigrationSweep } from "./Tenant/sweeps/fleetMigrations.ts";

export { runGroupMembershipSweep } from "./Tenant/sweeps/groupMembership.ts";

export { runInvitationExpirySweep } from "./Tenant/sweeps/invitationExpiry.ts";

export { runRetentionSweep } from "./Tenant/sweeps/retention.ts";

export { runScepLifecycleSweep } from "./Tenant/sweeps/scepLifecycle.ts";

export { runServerCertificateSweep } from "./Tenant/sweeps/serverCertificate.ts";

export { runStaleDeviceSweep } from "./Tenant/sweeps/staleDevices.ts";

export { runTenantJobSweep } from "./Tenant/sweeps/tenantJobs.ts";

export { runWebhookSweep } from "./Tenant/sweeps/webhooks.ts";

export type {
  AppleInventorySweepOptions,
  AppleInventorySweepResult,
} from "./Tenant/sweeps/appleInventory.ts";

export type {
  ArchiveRetentionSweepOptions,
  ArchiveRetentionSweepResult,
} from "./Tenant/sweeps/archiveRetention.ts";

export type {
  AuthSessionSweepOptions,
  AuthSessionSweepResult,
} from "./Tenant/sweeps/authSessions.ts";

export type { BillingUsageSweepOptions, BillingUsageSweepResult } from "./Tenant/sweeps/billing.ts";

export type { CommandSweepOptions, CommandSweepResult } from "./Tenant/sweeps/commands.ts";

export type {
  EntraConsentCleanupSweepOptions,
  EntraConsentCleanupSweepResult,
  EntraConsentRevocationOutcome,
} from "./Tenant/sweeps/entraConsent.ts";

export type {
  CredentialAlertRecipient,
  CredentialAlertSweepOptions,
  CredentialAlertSweepResult,
  CredentialAlertThreshold,
  CredentialExpiryNotification,
  CredentialExpiryNotifier,
} from "./Tenant/sweeps/credentialAlerts.ts";

export type {
  CredentialIssuanceDomain,
  CredentialIssuanceDomainObservation,
  CredentialIssuanceSweepOptions,
  CredentialIssuanceSweepResult,
} from "./Tenant/sweeps/credentialIssuance.ts";

export type {
  DashboardReportSweepOptions,
  DashboardReportSweepResult,
} from "./Tenant/sweeps/dashboardReports.ts";

export type {
  EmailOutboxSweepOptions,
  EmailOutboxSweepResult,
} from "./Tenant/sweeps/emailOutbox.ts";

export type {
  FleetMigrationSweepOptions,
  FleetMigrationSweepResult,
} from "./Tenant/sweeps/fleetMigrations.ts";

export type {
  GroupMembershipSweepOptions,
  GroupMembershipSweepResult,
} from "./Tenant/sweeps/groupMembership.ts";

export type {
  InvitationExpirySweepOptions,
  InvitationExpirySweepResult,
} from "./Tenant/sweeps/invitationExpiry.ts";

export type {
  MaintenanceOptions,
  MaintenanceResult,
  MaintenanceSweepContext,
  MaintenanceSweepDefinition,
} from "./Tenant/sweeps/types.ts";

export type { MaintenanceRunConfig } from "./Tenant/maintenance.ts";

export type { RetentionSweepOptions, RetentionSweepResult } from "./Tenant/sweeps/retention.ts";

export type {
  ScepLifecycleSweepOptions,
  ScepLifecycleSweepResult,
} from "./Tenant/sweeps/scepLifecycle.ts";

export type {
  ServerCertificateSweepOptions,
  ServerCertificateSweepResult,
} from "./Tenant/sweeps/serverCertificate.ts";

export type {
  StaleDeviceSweepOptions,
  StaleDeviceSweepResult,
} from "./Tenant/sweeps/staleDevices.ts";

export type { TenantJobSweepOptions } from "./Tenant/sweeps/tenantJobs.ts";

export type {
  VppClientLoader,
  VppSyncSweepOptions,
  VppSyncSweepResult,
} from "./Tenant/sweeps/vpp.ts";

export type { WebhookSweepOptions, WebhookSweepResult } from "./Tenant/sweeps/webhooks.ts";

export {
  BACKUP_CONCURRENCY,
  BACKUP_ERROR_MAX_LENGTH,
  BACKUP_RUN_RETENTION_DAYS,
  backupObjectKey,
  backupRunFromRow,
  describeBackupError,
  listTenantBackups,
  pruneBackups,
  runScheduledBackups,
  runTenantBackup,
} from "./Tenant/backup.ts";

export type {
  BackupActor,
  BackupRetention,
  BackupStatus,
  BackupTrigger,
  PruneBackupsResult,
  RunTenantBackupOptions,
  ScheduledBackupsResult,
  TenantBackupResult,
} from "./Tenant/backup.ts";

export { buildTenantExport } from "./Tenant/tenantExport.ts";

export type { TenantExportBundle } from "./Tenant/tenantExport.ts";

export {
  buildTenantCutover,
  preflightTenantOriginSwitch,
  TenantCutoverError,
} from "./Tenant/cutover.ts";

export type { TenantCutoverExport } from "./Tenant/cutover.ts";

export { importTenantCutover, previewTenantCutover } from "./Tenant/cutoverImport.ts";

export type { CutoverActor, CutoverImportOptions, CutoverTarget } from "./Tenant/cutoverImport.ts";

export {
  applyTenantBundle,
  isTenantApplicationObjectKey,
  redactAuditObjectKeys,
  tenantApplicationObjectPrefix,
} from "./Tenant/tenantRestore.ts";

export type { TenantRestoreApplied, TenantRestoreTransaction } from "./Tenant/tenantRestore.ts";

export {
  ENTRA_GRAPH_NOT_CONFIGURED,
  ENTRA_SYNC_CONCURRENCY,
  ENTRA_SYNC_STALE_MS,
  acquireEntraSyncLock,
  isEntraSyncDue,
  linkedDeviceIdsForUsers,
  runEntraDirectorySyncForTenant,
  runScheduledEntraSync,
  syncEntraDirectory,
} from "@mattrax/entra-id";

export type {
  EntraDirectorySyncOutcome,
  EntraSyncLockState,
  EntraSyncProgress,
  EntraSyncScheduleState,
  EntraSyncTrigger,
  ScheduledEntraSyncResult,
} from "@mattrax/entra-id";

export { directoryProviderRegistry } from "./Directory/registry.ts";

export {
  GOOGLE_SYNC_CONCURRENCY,
  GOOGLE_SYNC_STALE_MS,
  GOOGLE_WORKSPACE_NOT_CONFIGURED,
  acquireGoogleSyncLock,
  googleDirectorySyncStatus,
  isGoogleSyncDue,
  loadGoogleDirectoryConfig,
  runGoogleDirectorySyncForTenant,
  runScheduledGoogleSync,
} from "@mattrax/google-workspace";

export type {
  GoogleDirectorySyncOutcome,
  GoogleDirectorySyncRow,
  GoogleDirectorySyncStatusView,
  GoogleSyncLockState,
  GoogleSyncTrigger,
  LoadedGoogleCredentials,
  ScheduledGoogleSyncResult,
} from "@mattrax/google-workspace";

export { claimEnrollmentAnswers } from "@mattrax/mdm-core";

export { syncDirectoryGroup, syncDirectoryGroupsForTenant } from "@mattrax/mdm-core";

export type { DirectoryGroupSyncOptions, DirectoryGroupSyncResult } from "@mattrax/mdm-core";

export {
  WEBHOOK_DELIVERY_RETENTION_DAYS,
  WEBHOOK_DELIVERY_TIMEOUT_MS,
  WEBHOOK_MAX_RETRY_ATTEMPTS,
  generateWebhookSecret,
  pruneWebhookDeliveries,
  retryFailedWebhookDeliveries,
  sendTestWebhook,
  signWebhookDelivery,
  verifyWebhookSignature,
} from "@mattrax/mdm-core";

export type {
  WebhookDeliveryOutcome,
  WebhookRetryOptions,
  WebhookRetryResult,
} from "@mattrax/mdm-core";

export {
  APNS_RENEWAL_URL,
  CREDENTIAL_CRITICAL_DAYS,
  CREDENTIAL_WARNING_DAYS,
  apnsCredentialHealth,
  credentialLevel,
  daysUntilExpiry,
  loadCredentialHealth,
  parseCertificateNotAfter,
  serverCertificateInfo,
  summarizeDeviceCertificates,
} from "./Device/credentialHealth.ts";

export type { CredentialHealth, DeviceCertificateRecord } from "./Device/credentialHealth.ts";

export type {
  DomainCertificateRequest,
  DomainCertificateRequester,
} from "./Device/credentialIssuance.ts";

export {
  loadScepCaState,
  loadTrustedScepCaCertificates,
  purgeExpiredScepCaTrust,
  rotateDueScepCas,
  scepCaStateFromRows,
} from "./Scep/scepLifecycle.ts";

export type {
  ScepCaRotationSweepResult,
  ScepCaState,
  ScepIssuedIdentity,
  ScepRetiredCaState,
} from "./Scep/scepLifecycle.ts";

export {
  SERVER_CERTIFICATE_CHECK_INTERVAL_MINUTES,
  SERVER_CERTIFICATE_CRITICAL_DAYS,
  SERVER_CERTIFICATE_PROBE_TIMEOUT_MS,
  SERVER_CERTIFICATE_WARNING_DAYS,
  ServerCertificateProbeError,
  loadServerCertificateInfo,
  probeServerCertificate,
  runServerCertificateCheck,
  serverCertificatePeerFromDer,
} from "./Scep/serverCertificate.ts";

export type {
  ServerCertificateCheckResult,
  ServerCertificatePeer,
  ServerCertificateProbe,
  ServerCertificateProbeFailureKind,
  ServerCertificateProbeOptions,
} from "./Scep/serverCertificate.ts";

// Composition helpers used by @mattrax/enterprise-api. They remain internal to
// the backend; the API package is the only consumer outside this package.
export {
  attributeCsvCells,
  attributeCsvHeaders,
  attributeDefinitionRow,
  attributeValuesProblem,
  collectScriptAttributeValues,
  definitionInputProblem,
  listAttributeDefinitions,
  loadDeviceAttributeCollection,
  loadDeviceAttributes,
  loadEnrollmentQuestions,
  mergeAttributeValues,
  normalizeDefinitionOptions,
  parseAttributeCsv,
} from "./Policy/attributes.ts";

export {
  AUTOPILOT_IMPORT_MAX_BYTES,
  AUTOPILOT_IMPORT_MAX_ROWS,
  AutopilotError,
  assignAutopilotProfile,
  autopilotDeviceInfo,
  autopilotProfileInfo,
  createAutopilotProfile,
  deleteAutopilotDevice,
  importAutopilotDevices,
  listAutopilotProfiles,
  normalizeAutopilotSerial,
  parseAutopilotCsv,
  syncAutopilotDevices,
  updateAutopilotProfile,
  validateAutopilotProfileInput,
  type AutopilotProfileValues,
} from "./Autopilot/autopilot.ts";

export { setBackupRetention, deleteBackupRun, BackupActionError } from "./Tenant/backup.ts";

export {
  deviceBucket,
  normalizeWidgetConfig,
  normalizeWidgetLayout,
  softwareBucket,
  toBuckets,
} from "./Policy/dashboardQuery.ts";

export {
  deviceQueryNeedsApplications,
  loadDeviceSnapshots,
  rowDeviceHealth,
  runDashboardQuery,
  runDashboardQueryBatch,
} from "./Dashboard/dashboardQuery.ts";

export type { DeviceDashboardSnapshot } from "./Dashboard/dashboardQuery.ts";

export {
  buildReportDocument,
  nextScheduledReportSlot,
  normalizeReportEmails,
  reportAttachment,
  reportCsv,
  reportEmailText,
  reportHtml,
  reportPdf,
  reportScheduleProblem,
  REPORT_RUN_MAX_ATTEMPTS,
  scheduledReportSlot,
} from "./Dashboard/report.ts";

export type {
  ReportAttachment,
  ReportDocument,
  ReportSection,
  ScheduledReportSlot,
} from "./Dashboard/report.ts";

export {
  DASHBOARD_REPORT_RUN_RETENTION_DAYS,
  dashboardReportInfo,
  dashboardReportRunInfo,
  listDashboardReportRuns,
  loadDashboardReportDocument,
  purgeDashboardReportRuns,
  resolveReportRecipients,
  runScheduledReports,
  sendDashboardReportNow,
  validateReportRecipients,
} from "./Dashboard/reportRun.ts";

export type {
  DashboardReportRow,
  DashboardReportRunRow,
  ReportRecipientResult,
  RunScheduledReportsOptions,
  RunScheduledReportsResult,
  SendReportNowResult,
} from "./Dashboard/reportRun.ts";

export {
  DEVICE_ACTIVITY_AUDIT_PREFIX,
  DEVICE_ACTIVITY_COMMAND_PREFIX,
  decodeDeviceActivityCursor,
  deviceActivityPage,
  deviceActivitySourceKeyset,
  normalizeDeviceActivityLimit,
  type DeviceActivitySourceKeyset,
} from "./Device/deviceActivity.ts";

export {
  countDeviceHealth,
  deriveDeviceHealth,
  groupDeviceHealthReasons,
  normalizeDeviceHealth,
} from "@mattrax/enterprise-domain";

export {
  DEFAULT_SOFTWARE_UPDATE_CACHE_TTL_MS,
  DEFAULT_SOFTWARE_UPDATE_RETRY_MS,
  DEFAULT_SOFTWARE_UPDATE_TIMEOUT_MS,
  MAX_SOFTWARE_UPDATE_FEED_BYTES,
  MAX_SOFTWARE_UPDATE_CACHE_URLS,
  SOFA_MACOS_FEED_ID,
  SOFA_MACOS_FEED_URL,
  SoftwareUpdateCache,
  SoftwareUpdateBackground,
  loadSoftwareUpdateCatalog,
  type LoadSoftwareUpdateCatalogOptions,
  type SoftwareUpdateCatalogState,
  type SoftwareUpdateFetchResult,
} from "./Device/softwareUpdates.ts";

export {
  ENTITY_LIST_DEFAULT_LIMIT,
  ENTITY_LIST_MAX_LIMIT,
  normalizeEntityListQuery,
  type EntityListQuery,
  type NormalizedEntityListQuery,
} from "./Search/entityList.ts";

export {
  DEVICE_EXPORT_MAX_ROWS,
  deviceSearchMatchMode,
  deviceSearchPlatforms,
  deviceSearchStatuses,
  deviceSearchTimestampFormats,
  isDeviceTimestampSearch,
  normalizeDeviceSearchQuery,
  platformLabel,
  toCsv,
  type DeviceSearchFilters,
  type DeviceSearchMatch,
} from "./Device/deviceSearch.ts";

export {
  confirmFleetMigrationEntry,
  createFleetMigration,
  deleteFleetMigration,
  exportFleetMigration,
  fleetMigrationCounts,
  fleetMigrationExportCsv,
  fleetMigrationExportJson,
  fleetMigrationExportRows,
  getFleetMigration,
  issueFleetMigrationUnenrol,
  listFleetMigrations,
  markFleetMigrationUnenrolled,
  reconcileFleetMigration,
  sweepFleetMigrations,
  type FleetMigrationExportRow,
  type FleetMigrationProblem,
} from "./Device/fleetMigration.ts";

export {
  ENROLLMENT_ATTEMPT_DEDUPE_MS,
  ENROLLMENT_ATTEMPT_PER_CLIENT_LIMIT,
} from "./Device/enrollmentAttempts.ts";

export { canEnrollDevice } from "./Device/enrollmentLimit.ts";

export {
  EMAIL_CODE_TTL_MS,
  emailCodeHash,
  generateEmailCode,
  parseStoredCredentialScopes,
} from "./Identity/enterpriseAuth.ts";

export {
  EscrowKeyError,
  escrowKeyInfo,
  generateTenantEscrowKey,
  loadTenantEscrowKey,
  revealRecoveryKey,
  uploadTenantEscrowKey,
} from "./Device/fdeEscrow.ts";

export { extractMobileconfigPlist, parseMobileconfigPreview } from "./Policy/mobileconfig.ts";

export {
  R2Storage,
  base64ToBytes,
  bytesToBase64,
  sha256Hex as storageSha256Hex,
  type R2Bucket,
} from "./Policy/policyApplicationStorage.ts";

export { applePushService, summarizeApplePushHealth } from "./Device/push.ts";

export { cookieValue } from "./Account/ssrToken.ts";

export {
  enqueueTenantRestore,
  restoreTenantFromBackup,
  restoreTenantFromUploadedBundle,
  runTenantRestoreJob,
  tenantRestoreInputKey,
  validateTenantRestoreBundle,
} from "./Tenant/tenantRestore.ts";

export { TenantRestoreError } from "./Tenant/restoreError.ts";

export {
  assertNoActiveTenantTransfer,
  claimTenantJob,
  completeTenantJob,
  describeJobError,
  heartbeatTenantJob,
  TenantJobClaimLost,
  TenantJobConflict,
  withTenantJobHeartbeat,
  enqueueTenantJob,
  failTenantJobAttempt,
  findTenantJob,
  listTenantJobs,
  runTenantJob,
  runTenantJobSweep as runTenantJobSweepCore,
  tenantJobInfo,
  TENANT_JOB_MAX_ATTEMPTS,
  TENANT_JOB_MAX_CLAIMS,
  TENANT_JOB_RETRY_BASE_MS,
  TENANT_JOB_STALE_AFTER_MS,
  TENANT_JOB_SWEEP_BATCH,
} from "./Tenant/jobs.ts";

export type {
  EnqueueTenantJobInput,
  TenantJobClaim,
  TenantJobDb,
  TenantJobHandler,
  TenantJobHandlers,
  TenantJobRow,
  TenantJobRunOptions,
  TenantJobSweepResult as TenantJobSweepCoreResult,
} from "./Tenant/jobs.ts";

export { cleanupTenantJobInputs, makeTenantJobHandlers } from "./Tenant/jobHandlers.ts";

export { enqueueTenantBackup, runTenantBackupJob } from "./Tenant/backup.ts";

export { enqueueTenantExport, runTenantExportJob } from "./Tenant/tenantExportJob.ts";

export { EXPORT_PAGE_SIZE, readExportSectionPage } from "./Tenant/tenantExportStream.ts";

export {
  enqueueTenantCutoverExport,
  enqueueTenantCutoverImport,
  runTenantCutoverExportJob,
  runTenantCutoverImportJob,
} from "./Tenant/cutoverJob.ts";

export {
  artifactManifestKey,
  artifactPartKey,
  artifactPrefix,
  deleteArtifact,
  readArtifact,
} from "./Tenant/artifact.ts";

export type { ArtifactManifest, ArtifactRead } from "./Tenant/artifact.ts";

export {
  applyRestoreBundle,
  initialRestoreCursor,
  restoreApplied,
  restoreIdsFor,
  restoreScopedId,
  runRestoreStep,
  RESTORE_CHUNK_SIZE,
  RESTORE_PHASES,
} from "./Tenant/tenantRestoreApply.ts";

export type { RestoreApplyContext, RestoreCursor } from "./Tenant/tenantRestoreApply.ts";

export {
  collectTenantStorageUsage,
  StorageUsageCache,
  STORAGE_SCAN_MAX_OBJECTS,
  STORAGE_USAGE_CACHE_TTL_MS,
  type StorageUsageCacheOptions,
} from "./Tenant/storageUsage.ts";

export {
  teardownTenant,
  TenantTeardownStepFailed,
  type DeviceUnenrollSummary,
  type UnreachableDevice,
} from "./Tenant/tenantTeardown.ts";

export {
  buildMsixHostedInstallXml,
  isMsiInstaller,
  recordWindowsAgentApplicationResult,
  windowsAgentApplicationCommands,
  windowsWin32CommandPayload,
  windowsWin32PayloadProblem,
  windowsKindForCatalogueKind,
  WINDOWS_AGENT_CAPABILITY,
  deviceHasWindowsAgent,
  isMsiProductCode,
  isWindowsPackageFamilyName,
  MSI_INSTALL_LOCURI_PREFIX,
  normalizeMsiProductCode,
  WINDOWS_MODERN_APP_INSTALLATION_PREFIX,
  WINDOWS_MODERN_APP_MANAGEMENT_PREFIX,
  windowsMsiInstallPayload,
  windowsMsiUninstallPayload,
  windowsMsixInstallPayloads,
  windowsMsixUninstallPayload,
  windowsPackageKindFor,
  windowsPackageKindUnsupportedReason,
  windowsStoreInstallPayload,
  windowsStoreUninstallPayload,
} from "./Device/windowsApplications.ts";

export type { WindowsPackageKind, WindowsPackagePayload } from "./Device/windowsApplications.ts";

export type { DeviceActivityPage } from "./Device/deviceActivity.ts";

export {
  loadSoftwareComplianceOrganization,
  loadSoftwareComplianceReport,
} from "./Software/complianceReport.ts";
export type { SoftwareComplianceOrganization } from "./Software/complianceReport.ts";

export type { RecoveryRequestResult, RecoveryVerifyResult } from "./Account/recovery.ts";

export type { TenantBundleRestoreResult, TenantRestoreResult } from "./Tenant/tenantRestore.ts";

export type { SubscriptionReclamation } from "./Tenant/tenantTeardown.ts";

export type {
  EnterpriseConfiguration,
  EnterpriseDb,
  EnterpriseDevice,
  EnterpriseEnrollment,
  EnterpriseGroup,
  EnterpriseGroupChildGroup,
  EnterpriseGroupDevice,
  EnterpriseGroupExclusion,
  EnterpriseGroupPolicy,
  EnterpriseApplication,
  EnterpriseApplicationInstaller,
  EnterpriseOrganization,
  EnterprisePolicy,
  EnterpriseSchema,
} from "./schema.ts";

export { createEnterpriseSchema } from "./schema.ts";
