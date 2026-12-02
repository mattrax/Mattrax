import type {
  EnterpriseApiMethod,
  Permission,
  RAW_ROUTE_SERVICE_METHODS,
} from "@mattrax/enterprise-domain";

/**
 * Where a service method's tenant id sits in its argument list.
 *
 * - `"none"`: the method resolves no tenant membership (account, public or
 *   token-bound endpoints).
 * - `{ argument }`: the tenant id is the argument at that index.
 * - `"manual"`: the handler resolves and checks a tenant that is not a plain
 *   string argument (for example `payload.targetTenantId`), so the dispatch
 *   proxy provides no `RequiredPermission`.
 */
export type TenantPlacement =
  | "none"
  | "manual"
  | {
      /** Index into the method's arguments. */
      readonly argument: number;
    };

type TenantDispatchDescriptor = {
  readonly scope: "tenant";
  readonly permission: Permission;
  readonly tenant: TenantPlacement;
};

type UnprivilegedDispatchDescriptor = {
  readonly scope: "account" | "public";
  readonly permission: null;
  readonly tenant: "none";
};

/**
 * Everything the service proxy needs to know about one method: which tenant
 * permission it requires and where its tenant id lives. `scope` separates
 * account and public endpoints from tenant ones so neither can quietly acquire
 * a tenant permission.
 */
export type DispatchDescriptor = TenantDispatchDescriptor | UnprivilegedDispatchDescriptor;

/**
 * Service methods served as raw routes rather than contract endpoints, so they
 * are not part of {@link EnterpriseApiMethod}. They still flow through the
 * service proxy, so they need a descriptor too.
 */
export const RAW_ROUTE_METHODS = [
  "appleByodDiscovery",
  "getAppleByodEnrollmentProfile",
  "uploadWindowsDiagnostics",
] as const;

type Equal<A, B> =
  (<T>() => T extends A ? 1 : 2) extends <T>() => T extends B ? 1 : 2 ? true : false;

/** The local runtime list and the contract's list must stay identical. */
export type RawRouteMethodsMatchDomain =
  Equal<(typeof RAW_ROUTE_METHODS)[number], (typeof RAW_ROUTE_SERVICE_METHODS)[number]> extends true
    ? true
    : never;

type RawRouteMethod = (typeof RAW_ROUTE_METHODS)[number];

/**
 * The methods the service proxy can dispatch. Adding, renaming or removing an
 * operation without updating this table fails to compile.
 */
export type DispatchMethod = EnterpriseApiMethod | RawRouteMethod;

const account = {
  scope: "account",
  permission: null,
  tenant: "none",
} as const satisfies DispatchDescriptor;

const publicRoute = {
  scope: "public",
  permission: null,
  tenant: "none",
} as const satisfies DispatchDescriptor;

/** The ordinary shape: `(request, tenantId, ...)`. */
const tenant = (permission: Permission): TenantDispatchDescriptor => ({
  scope: "tenant",
  permission,
  tenant: { argument: 1 },
});

/**
 * The dispatch descriptor for every operation the enterprise service exposes.
 *
 * Each entry states the permission a caller needs and where the tenant id is.
 * The table is exhaustive over {@link EnterpriseApiMethod}, so a method that is
 * added, renamed or removed without a descriptor is a compile error instead of
 * silently falling back to the coarse tenant permission.
 */
export const DISPATCH_DESCRIPTORS = {
  // applications.read ---------------------------------------------
  downloadApplication: tenant("applications.read"),
  downloadApplicationInstaller: tenant("applications.read"),
  getApplication: tenant("applications.read"),
  getApplicationInventory: tenant("applications.read"),
  getApplicationCompliance: tenant("applications.read"),
  getDevicePatchStatus: tenant("applications.read"),
  getPatchPolicy: tenant("applications.read"),
  getSoftwareCompliance: tenant("applications.read"),
  exportSoftwareCompliance: tenant("applications.read"),
  listPatchPolicies: tenant("applications.read"),
  getSoftwareCatalogueTitle: tenant("applications.read"),
  listApplications: tenant("applications.read"),
  searchApplications: tenant("applications.read"),
  searchSoftwareCatalogue: tenant("applications.read"),

  // applications.write --------------------------------------------
  addSoftwareCatalogueTitle: tenant("applications.write"),
  createApplication: tenant("applications.write"),
  createLicensedSoftware: tenant("applications.write"),
  patchLicensedSoftware: tenant("applications.write"),
  deleteLicensedSoftware: tenant("applications.write"),
  deleteApplications: tenant("applications.write"),
  installApplication: tenant("applications.write"),
  patchApplicationStorefronts: tenant("applications.write"),
  refreshApplicationStorefronts: tenant("applications.write"),
  uninstallApplication: tenant("applications.write"),
  saveApplication: tenant("applications.write"),
  unlinkApplicationAssignments: tenant("applications.write"),
  uploadApplication: tenant("applications.write"),
  uploadApplicationInstaller: tenant("applications.write"),
  createPatchPolicy: tenant("applications.write"),
  deletePatchPolicy: tenant("applications.write"),
  patchPatchPolicy: tenant("applications.write"),
  queuePatchPolicyUpdates: tenant("applications.write"),

  // approvals.read ------------------------------------------------
  // Four-eyes approvals. Reading the queue exposes destructive intent and who
  // is deciding it, so it is not part of the read-only member baseline. A
  // requester also needs read access to see and cancel their own request.
  listApprovalPolicies: tenant("approvals.read"),

  // approvals.write -----------------------------------------------
  approveApprovalRequest: tenant("approvals.write"),
  createApprovalPolicy: tenant("approvals.write"),
  deleteApprovalPolicy: tenant("approvals.write"),
  patchApprovalPolicy: tenant("approvals.write"),
  rejectApprovalRequest: tenant("approvals.write"),

  // audit.read ----------------------------------------------------
  exportAuditLog: tenant("audit.read"),
  listAuditLog: tenant("audit.read"),
  recordMcpActivity: tenant("audit.read"),
  searchAuditLog: tenant("audit.read"),

  // backups.read --------------------------------------------------
  downloadTenantBackup: tenant("backups.read"),
  listTenantBackups: tenant("backups.read"),
  getTenantJob: tenant("tenant.read"),
  listTenantJobs: tenant("tenant.read"),

  // backups.write -------------------------------------------------
  deleteTenantBackup: tenant("backups.write"),
  pinTenantBackup: tenant("backups.write"),
  previewTenantBackupRestore: tenant("backups.write"),
  restoreTenantBackup: tenant("backups.write"),
  restoreTenantBackupFromUpload: tenant("backups.write"),
  runTenantBackup: tenant("backups.write"),
  unpinTenantBackup: tenant("backups.write"),

  // billing.read --------------------------------------------------
  billing: tenant("billing.read"),
  billingInvoices: tenant("billing.read"),

  // billing.write -------------------------------------------------
  billingCheckout: tenant("billing.write"),
  billingPortal: tenant("billing.write"),

  // dashboards.read -----------------------------------------------
  exportDashboardReport: tenant("dashboards.read"),
  getDashboard: tenant("dashboards.read"),
  getTenantOverview: tenant("dashboards.read"),
  listDashboardReportRuns: tenant("dashboards.read"),
  listDashboardReports: tenant("dashboards.read"),
  listDashboards: tenant("dashboards.read"),
  queryDashboard: tenant("dashboards.read"),
  queryDashboardBatch: tenant("dashboards.read"),

  // dashboards.write ----------------------------------------------
  createDashboard: tenant("dashboards.write"),
  createDashboardReport: tenant("dashboards.write"),
  createDashboardWidget: tenant("dashboards.write"),
  deleteDashboard: tenant("dashboards.write"),
  deleteDashboardReport: tenant("dashboards.write"),
  deleteDashboardWidget: tenant("dashboards.write"),
  patchDashboard: tenant("dashboards.write"),
  patchDashboardLayout: tenant("dashboards.write"),
  patchDashboardReport: tenant("dashboards.write"),
  patchDashboardWidget: tenant("dashboards.write"),
  sendDashboardReport: tenant("dashboards.write"),

  // devices.command -----------------------------------------------
  deviceAction: tenant("devices.command"),
  downloadDeviceDiagnostics: tenant("devices.command"),

  // devices.handover ----------------------------------------------
  // A handover archive contains every escrowed secret a device has, so it has
  // its own permission instead of riding on devices.write or recovery_key.
  createDeviceHandover: tenant("devices.handover"),
  downloadDeviceHandover: tenant("devices.handover"),

  // devices.read --------------------------------------------------
  // Members without manage-devices rights still curate their own private
  // views. The handler enforces the extra `devices.write` gate when a view is
  // published to the tenant or a tenant view is edited.
  createDeviceView: tenant("devices.read"),
  deleteDeviceView: tenant("devices.read"),
  // The impact read returns presence metadata only, the same data the device
  // detail page already exposes.
  deviceHandoverImpact: tenant("devices.read"),
  exportDevices: tenant("devices.read"),
  exportFleetMigration: tenant("devices.read"),
  getCredentialHealth: tenant("devices.read"),
  getDevice: tenant("devices.read"),
  getDeviceActivity: tenant("devices.read"),
  getDeviceEffectivePolicy: tenant("devices.read"),
  getDeviceHealth: tenant("devices.read"),
  getDeviceHealthSummary: tenant("devices.read"),
  getDevicePushHealth: tenant("devices.read"),
  getDeviceUsers: tenant("devices.read"),
  // BitLocker and LAPS metadata contains no secret, but it is device security
  // state rather than ordinary inventory.
  getDeviceWindowsSecurity: tenant("devices.read"),
  getFleetMigration: tenant("devices.read"),
  getOsFleet: tenant("devices.read"),
  getPolicyVariables: tenant("devices.read"),
  getSoftwareUpdateSummary: tenant("devices.read"),
  getTenantOsPolicy: tenant("devices.read"),
  getWindowsUpdatePolicy: tenant("devices.read"),
  listAttributes: tenant("devices.read"),
  listDeviceAppleUsers: tenant("devices.read"),
  listDeviceApplications: tenant("devices.read"),
  listDeviceAttributeCollection: tenant("devices.read"),
  listDeviceCommands: tenant("devices.read"),
  listDeviceDeclarations: tenant("devices.read"),
  listDeviceDiagnostics: tenant("devices.read"),
  listDevicePreRegistrations: tenant("devices.read"),
  listDevices: tenant("devices.read"),
  listDeviceViews: tenant("devices.read"),
  listEnrollmentQuestions: tenant("devices.read"),
  listFleetMigrations: tenant("devices.read"),
  listWindowsFailures: tenant("devices.read"),
  patchDeviceView: tenant("devices.read"),
  searchDevices: tenant("devices.read"),
  setDefaultDeviceView: tenant("devices.read"),

  // devices.recovery_key ------------------------------------------
  getDeviceActivationLockBypassCode: tenant("devices.recovery_key"),
  // Windows LAPS and BitLocker material use the same reveal permission and a
  // mandatory reason; the handlers also require a fresh step-up.
  getDeviceLapsPassword: tenant("devices.recovery_key"),
  // Managed-admin passwords and Activation Lock bypass codes are device
  // secrets: reading them is as sensitive as the recovery key.
  getDeviceLocalAdmin: tenant("devices.recovery_key"),
  getDeviceRecoveryKey: tenant("devices.recovery_key"),
  revealDeviceBitlockerKey: tenant("devices.recovery_key"),

  // devices.write -------------------------------------------------
  bindAppleUserIdentity: tenant("devices.write"),
  confirmFleetMigrationEntry: tenant("devices.write"),
  createAttribute: tenant("devices.write"),
  createFleetMigration: tenant("devices.write"),
  deleteAttribute: tenant("devices.write"),
  deleteDevicePreRegistration: tenant("devices.write"),
  deleteDevicePreRegistrations: tenant("devices.write"),
  deleteDevices: tenant("devices.write"),
  deleteFleetMigration: tenant("devices.write"),
  deviceAppleUserAction: tenant("devices.write"),
  deviceUnenroll: tenant("devices.write"),
  importDeviceAttributes: tenant("devices.write"),
  importDevicePreRegistrations: tenant("devices.write"),
  issueFleetMigrationUnenrol: tenant("devices.write"),
  markFleetMigrationUnenrolled: tenant("devices.write"),
  patchAttribute: tenant("devices.write"),
  patchDevice: tenant("devices.write"),
  patchTenantOsPolicy: tenant("devices.write"),
  patchWindowsUpdatePolicy: tenant("devices.write"),
  revokeDeviceIdentity: tenant("devices.write"),
  setDeviceAttributes: tenant("devices.write"),
  setDeviceUsers: tenant("devices.write"),
  unbindAppleUserIdentity: tenant("devices.write"),

  // enrollment.read -----------------------------------------------
  getAdeEnrollmentProfile: {
    scope: "tenant",
    permission: "enrollment.read",
    tenant: "none",
  },
  getAppleByodConfig: tenant("enrollment.read"),
  getAppleWatchEnrollmentProfile: publicRoute,
  getAppleEnrollmentProfile: {
    scope: "tenant",
    permission: "enrollment.read",
    tenant: "none",
  },
  getTenantEnrollment: tenant("enrollment.read"),
  getTenantScepCa: tenant("enrollment.read"),
  listEnrollmentAttempts: tenant("enrollment.read"),

  // enrollment.write ----------------------------------------------
  confirmAppleByodHardware: tenant("enrollment.write"),
  importTenantScepCa: tenant("enrollment.write"),
  patchAppleByodConfig: tenant("enrollment.write"),
  patchEnrollmentQuestions: tenant("enrollment.write"),
  patchTenantEnrollment: tenant("enrollment.write"),
  resetTenantEnrollment: tenant("enrollment.write"),
  rotateTenantScepCa: tenant("enrollment.write"),
  testAppleByodConfig: tenant("enrollment.write"),

  // groups.read ---------------------------------------------------
  getGroup: tenant("groups.read"),
  getGroupScope: tenant("groups.read"),
  listGroups: tenant("groups.read"),
  previewGroup: tenant("groups.read"),
  searchGroups: tenant("groups.read"),

  // groups.write --------------------------------------------------
  createGroup: tenant("groups.write"),
  deleteGroups: tenant("groups.write"),
  duplicateGroup: tenant("groups.write"),
  saveGroup: tenant("groups.write"),
  syncGroups: tenant("groups.write"),

  // identity.read -------------------------------------------------
  getEntraCompliance: tenant("identity.read"),
  getEntraDirectorySync: tenant("identity.read"),
  getGoogleDirectorySync: tenant("identity.read"),
  getSsoConfig: tenant("identity.read"),
  listEntraDomains: tenant("identity.read"),
  listScimTokens: tenant("identity.read"),
  previewEntraCompliance: tenant("identity.read"),

  // identity.write ------------------------------------------------
  createScimToken: tenant("identity.write"),
  deleteGoogleDirectoryCredentials: tenant("identity.write"),
  linkDirectoryUserSso: tenant("identity.write"),
  patchEntraCompliance: tenant("identity.write"),
  patchEntraDirectorySync: tenant("identity.write"),
  patchGoogleDirectorySync: tenant("identity.write"),
  patchSsoConfig: tenant("identity.write"),
  putGoogleDirectoryCredentials: tenant("identity.write"),
  refreshEntraDomains: tenant("identity.write"),
  revokeScimToken: tenant("identity.write"),
  syncEntraCompliance: tenant("identity.write"),
  syncEntraDirectory: tenant("identity.write"),
  syncGoogleDirectory: tenant("identity.write"),

  // management.read -----------------------------------------------
  getAbmDevice: tenant("management.read"),
  getAbmDeviceProfileUrl: tenant("management.read"),
  getApns: tenant("management.read"),
  getAppleBusinessManager: tenant("management.read"),
  getAppleSchoolManager: tenant("management.read"),
  getAsmDevice: tenant("management.read"),
  getAsmDeviceProfileUrl: tenant("management.read"),
  getAutopilotSettings: tenant("management.read"),
  getTenantAndroid: tenant("management.read"),
  getVpp: tenant("management.read"),
  listAbmDevices: tenant("management.read"),
  listAsmDevices: tenant("management.read"),
  listAutopilotDevices: tenant("management.read"),
  listAutopilotProfiles: tenant("management.read"),
  listVppAssets: tenant("management.read"),
  listVppFleet: tenant("management.read"),
  listVppAssignments: tenant("management.read"),

  // management.write ----------------------------------------------
  assignAppleBusinessManagerDevice: tenant("management.write"),
  assignAsmDevice: tenant("management.write"),
  assignVppUsers: tenant("management.write"),
  assignAutopilotProfile: tenant("management.write"),
  createAndroidSignup: tenant("management.write"),
  createAutopilotProfile: tenant("management.write"),
  deleteAppleBusinessManagerToken: tenant("management.write"),
  deleteAsmApiCredential: tenant("management.write"),
  deleteAsmRosterCredential: tenant("management.write"),
  deleteAutopilotDevice: tenant("management.write"),
  deleteVppToken: tenant("management.write"),
  // Generating a CSR creates/replaces a pending APNs key pair.
  getApnsCsr: tenant("management.write"),
  getApnsIdentity: tenant("management.read"),
  importAutopilotDevices: tenant("management.write"),
  installVppAsset: tenant("management.write"),
  patchTenantAndroid: tenant("management.write"),
  releaseVppAsset: tenant("management.write"),
  releaseVppUsers: tenant("management.write"),
  syncAppleBusinessManager: tenant("management.write"),
  syncAsmDevices: tenant("management.write"),
  syncAsmRoster: tenant("identity.write"),
  syncAutopilotDevices: tenant("management.write"),
  syncTenantAndroid: tenant("management.write"),
  syncVpp: tenant("management.write"),
  updateAutopilotProfile: tenant("management.write"),
  uploadApns: tenant("management.write"),
  updateAsmEducationSettings: tenant("management.write"),
  uploadAppleBusinessManagerToken: tenant("management.write"),
  uploadAsmApiCredential: tenant("management.write"),
  uploadAsmRosterCredential: tenant("management.write"),
  uploadVppToken: tenant("management.write"),

  // members.read --------------------------------------------------
  getTenantInvitationOptions: tenant("members.read"),
  getTenantOwnershipTransfer: tenant("members.read"),
  // The detail view is the same directory data plus (permission-filtered)
  // device and policy sections, so the directory permission gates the read.
  getUser: tenant("members.read"),
  // Directory lists expose member names and email addresses, so they need the
  // same permission as the member list rather than plain tenant read.
  listDirectory: tenant("members.read"),
  searchDirectoryGroups: tenant("members.read"),
  listTenantAccounts: tenant("members.read"),
  listTenantInvitations: tenant("members.read"),
  // Merge candidates and the dry run expose the same directory rows as the
  // detail view. The merge itself folds people together, so it needs write.
  listUserMergeCandidates: tenant("members.read"),
  listUsers: tenant("members.read"),
  previewDirectoryUserMerge: tenant("members.read"),
  searchUsers: tenant("members.read"),

  // members.write -------------------------------------------------
  addUserGroupMembers: tenant("members.write"),
  cancelTenantInvitation: tenant("members.write"),
  inviteTenantAccount: tenant("members.write"),
  // Merging directory people rewrites every edge that scopes policy to them.
  mergeDirectoryUsers: tenant("members.write"),
  patchTenantAccount: tenant("members.write"),
  patchTenantAccountRoles: tenant("members.write"),
  removeTenantAccount: tenant("members.write"),
  requestTenantOwnershipTransfer: tenant("members.write"),
  resendTenantInvitation: tenant("members.write"),

  // policies.read -------------------------------------------------
  downloadPolicyApplication: tenant("policies.read"),
  getPolicy: tenant("policies.read"),
  getPolicyAssignments: tenant("policies.read"),
  getPolicyDeploymentDevices: tenant("policies.read"),
  getPolicyScope: tenant("policies.read"),
  listPolicies: tenant("policies.read"),
  listPolicyDeployments: tenant("policies.read"),
  searchPolicies: tenant("policies.read"),

  // policies.write ------------------------------------------------
  createPolicy: tenant("policies.write"),
  deletePolicies: tenant("policies.write"),
  duplicatePolicy: tenant("policies.write"),
  patchPolicy: tenant("policies.write"),
  patchPolicyAssignments: tenant("policies.write"),
  rollbackPolicy: tenant("policies.write"),
  syncPolicies: tenant("policies.write"),
  uploadPolicyApplication: tenant("policies.write"),

  // End-user portal (session only) --------------------------------
  // The account is resolved to a directory person in the slug's tenant, so no
  // tenant permission applies. The service checks the tenant switch, item
  // publication, assignment and device ownership itself.
  getSelfServiceEntry: account,
  getSelfServiceEntryApproval: account,
  installSelfServiceEntryApplication: account,
  runSelfServiceEntryScript: account,

  // self_service.read ---------------------------------------------
  getSelfServicePortal: tenant("self_service.read"),

  // self_service.use ----------------------------------------------
  // The only member-writable operations: they install or run one item the
  // tenant has already published, scoped to a device linked to the caller.
  installSelfServiceApplication: tenant("self_service.use"),
  runSelfServiceScript: tenant("self_service.use"),

  // self_service.write --------------------------------------------
  getSelfServiceAdmin: tenant("self_service.write"),
  patchSelfServiceApplication: tenant("self_service.write"),
  patchSelfServiceScript: tenant("self_service.write"),
  patchSelfServiceSettings: tenant("self_service.write"),

  // restricted_software.read --------------------------------------
  getDeviceRestrictedSoftware: tenant("restricted_software.read"),
  getRestrictedSoftware: tenant("restricted_software.read"),
  listRestrictedSoftware: tenant("restricted_software.read"),
  listRestrictedSoftwareViolations: tenant("restricted_software.read"),

  // restricted_software.write -------------------------------------
  createRestrictedSoftware: tenant("restricted_software.write"),
  deleteRestrictedSoftware: tenant("restricted_software.write"),
  patchRestrictedSoftware: tenant("restricted_software.write"),
  patchRestrictedSoftwareAssignments: tenant("restricted_software.write"),

  // security.read -------------------------------------------------
  getDeviceSecurity: tenant("security.read"),
  getSecurityOverview: tenant("security.read"),
  listSecurityEvents: tenant("security.read"),

  // security.write ------------------------------------------------
  createSecurityProvider: tenant("security.write"),
  deleteSecurityProvider: tenant("security.write"),
  patchSecurityProvider: tenant("security.write"),
  patchSecuritySettings: tenant("security.write"),

  // roles.read ----------------------------------------------------
  listTenantRoles: tenant("roles.read"),

  // roles.write ---------------------------------------------------
  createTenantRole: tenant("roles.write"),
  deleteTenantRole: tenant("roles.write"),
  patchTenantRole: tenant("roles.write"),

  // scripts.read --------------------------------------------------
  getScript: tenant("scripts.read"),
  getScriptAssignments: tenant("scripts.read"),
  getScriptSettings: tenant("scripts.read"),
  listScriptExecutions: tenant("scripts.read"),
  listScripts: tenant("scripts.read"),

  // scripts.write -------------------------------------------------
  // "Collect now" queues a manual run, so it needs the same write
  // permission as Run on assigned devices.
  collectDeviceAttribute: tenant("scripts.write"),
  createScript: tenant("scripts.write"),
  deleteScript: tenant("scripts.write"),
  patchScript: tenant("scripts.write"),
  patchScriptAssignments: tenant("scripts.write"),
  patchScriptSettings: tenant("scripts.write"),
  runScript: tenant("scripts.write"),

  // tenant.delete -------------------------------------------------
  deleteTenant: tenant("tenant.delete"),

  // tenant.export -------------------------------------------------
  exportTenant: tenant("tenant.export"),
  exportTenantCutover: tenant("tenant.export"),
  // The handler narrows this to backups.read for a backup job and
  // tenant.export for an exported bundle/cutover archive.
  downloadTenantJobArtifact: tenant("tenant.read"),
  getTenantCutoverPreflight: tenant("tenant.export"),

  // tenant.import -------------------------------------------------
  importTenant: {
    scope: "tenant",
    permission: "tenant.import",
    tenant: "none",
  },
  importTenantCutover: {
    scope: "tenant",
    permission: "tenant.import",
    tenant: "manual",
  },
  previewTenantCutover: {
    scope: "tenant",
    permission: "tenant.import",
    tenant: "manual",
  },

  // tenant.read ---------------------------------------------------
  cancelApprovalRequest: tenant("tenant.read"),
  cancelTenantOwnershipTransfer: tenant("tenant.read"),
  // The FileVault escrow certificate is tenant configuration. Reading it is a
  // tenant read; replacing the key pair is a tenant write.
  getAppleFdeEscrowKey: tenant("tenant.read"),
  getApprovalRequest: tenant("tenant.read"),
  getTenant: tenant("tenant.read"),
  // The overview checklist is an aggregate read of data this role may already
  // see. Dismissing it is a personal preference, not a tenant change, so a
  // read-only member can still hide their own card.
  getTenantOnboarding: tenant("tenant.read"),
  // Tenant security settings are tenant-wide, not a device or member surface.
  getSidebarPreference: tenant("tenant.read"),
  getTenantSecurity: tenant("tenant.read"),
  // A requester can always list their own requests and cancel one without
  // holding the queue permission. The handlers enforce that restriction: the
  // method falls back to tenant.read, which every member already needs.
  listApprovalRequests: tenant("tenant.read"),
  patchTenantOnboarding: tenant("tenant.read"),
  search: tenant("tenant.read"),
  storageUsage: tenant("tenant.read"),

  // tenant.write --------------------------------------------------
  // Approving a break-glass recovery grants account access to this tenant, so
  // it stays behind the tenant write permission and the handler's step-up.
  approveAccountRecovery: tenant("tenant.write"),
  generateAppleFdeEscrowKey: tenant("tenant.write"),
  patchUserAppleAccount: tenant("members.write"),
  patchTenant: tenant("tenant.write"),
  saveSidebarPreference: tenant("tenant.read"),
  patchTenantSecurity: tenant("tenant.write"),
  uploadAppleFdeEscrowKey: tenant("tenant.write"),

  // webhooks.read -------------------------------------------------
  getWebhookDelivery: tenant("webhooks.read"),
  listWebhookDeliveries: tenant("webhooks.read"),
  listWebhookEndpoints: tenant("webhooks.read"),

  // webhooks.write ------------------------------------------------
  createWebhookEndpoint: tenant("webhooks.write"),
  deleteWebhookEndpoint: tenant("webhooks.write"),
  patchWebhookEndpoint: tenant("webhooks.write"),
  replayWebhookDelivery: tenant("webhooks.write"),
  rotateWebhookSecret: tenant("webhooks.write"),
  testWebhookEndpoint: tenant("webhooks.write"),

  // Account and session surface. These authenticate the caller but resolve no
  // tenant membership, so a tenant role cannot grant or widen them. The
  // auth-group operations (sign-in, passkey, session and TOTP ceremonies) live
  // here too: some run before a session exists, but none resolves a tenant.
  beginPasskeyEnrollment: account,
  beginPasskeyPending: account,
  beginPasskeyRegistration: account,
  beginPasskeySignIn: account,
  beginPasskeyStepUp: account,
  beginStepUpPasskey: account,
  beginTotpEnrollment: account,
  // SSR shell read: it returns only the caller's own account and memberships.
  bootstrap: account,
  cancelEmailChange: account,
  completePasskeyEnrollment: account,
  completePasskeyPending: account,
  completePasskeyRegistration: account,
  completePasskeySignIn: account,
  completePasskeyStepUp: account,
  completeStepUpPasskey: account,
  confirmTotpEnrollment: account,
  createApiToken: account,
  createTenant: account,
  deleteMe: account,
  disableTotp: account,
  exportAccountAuditLog: account,
  // Policy-editor helpers. They parse a caller-supplied profile for display
  // and never resolve a tenant, so they are authenticated account endpoints
  // rather than tenant-permission-gated ones.
  extractMobileconfig: account,
  getAccountDeletion: account,
  // The MCP gateway's identity + allowed-method lookup. It is authenticated by
  // the same bearer credential as the MCP call; tenant authorisation still
  // happens on every method that resolves a tenant.
  getMcpContext: account,
  getSession: account,
  listAccountSessions: account,
  listApiTokens: account,
  listLoginAttempts: account,
  listMcpConnections: account,
  listPasskeys: account,
  listTenants: account,
  // Account settings, sessions, credentials and step-up ceremonies. These
  // resolve the caller's account, not a tenant membership, so a tenant role
  // cannot grant or widen them. No account carries platform-wide authority.
  me: account,
  previewMobileconfig: account,
  recoverTotpPending: account,
  recoverySignIn: account,
  regenerateTotpRecoveryCodes: account,
  removeAccountPasskey: account,
  renamePasskey: account,
  renewSession: account,
  requestAccountRecovery: account,
  requestEmailChange: account,
  requestEmailVerification: account,
  requestRegistrationCode: account,
  requireSession: account,
  revokeAccountSession: account,
  revokeAllAccountSessions: account,
  revokeApiToken: account,
  revokeMcpConnection: account,
  searchAccountAuditLog: account,
  signOut: account,
  ssoSignIn: account,
  stepUpMethods: account,
  stepUpTotp: account,
  updateMe: account,
  verifyAccountRecovery: account,
  verifyEmail: account,
  verifyEmailChange: account,
  verifyRegistrationCode: account,
  verifyTotpPending: account,

  // Public, token-bound or agent surfaces. Each verifies its own credential,
  // device signature or bearer token before touching tenant data.
  // Public invitations: accepting and previewing are token-bound and gated by
  // the caller layer's rate limit instead of a tenant membership.
  acceptInvitation: publicRoute,
  acceptTenantOwnershipTransfer: publicRoute,
  // Public BYOD discovery and the token-bound enrollment/ADE/agent surfaces.
  // Each verifies its own credential, device signature or bearer token in the
  // handler before touching tenant data.
  appleByodDiscovery: publicRoute,
  enrollAdeDevice: publicRoute,
  getAppleByodEnrollmentProfile: publicRoute,
  getEnrollment: publicRoute,
  previewInvitation: publicRoute,
  previewTenantOwnershipTransfer: publicRoute,
  ingestSecurityWebhook: publicRoute,
  reportApplicationUsage: publicRoute,
  reportRestrictedSoftwareAgentResult: publicRoute,
  reportScriptAgentResult: publicRoute,
  reportSecurityAgent: publicRoute,
  reportWindowsActivation: publicRoute,
  reportWindowsAgentAppResult: publicRoute,
  submitEnrollmentAnswers: publicRoute,
  syncScriptAgent: publicRoute,
  syncWindowsAgentApps: publicRoute,
  uploadWindowsDiagnostics: publicRoute,
} satisfies Record<DispatchMethod, DispatchDescriptor>;

const DESCRIPTORS_BY_METHOD: ReadonlyMap<string, DispatchDescriptor> = new Map(
  Object.entries(DISPATCH_DESCRIPTORS),
);

/** Descriptor for a runtime method name, or undefined for an unknown string. */
export const descriptorForMethod = (method: string): DispatchDescriptor | undefined =>
  DESCRIPTORS_BY_METHOD.get(method);

/**
 * The tenant id a descriptor points at for one invocation, or undefined when
 * the method declares none or resolves it itself.
 *
 * Extraction is driven entirely by the table: a method whose tenant is not a
 * plain string argument must declare `"none"` or `"manual"`, and the proxy
 * never guesses from the argument's runtime type.
 */
export const tenantIdForDispatch = (
  descriptor: DispatchDescriptor,
  args: ReadonlyArray<unknown>,
): string | undefined => {
  const placement = descriptor.tenant;

  if (placement === "none" || placement === "manual") return undefined;

  const argument = args[placement.argument];

  return typeof argument === "string" ? argument : undefined;
};
