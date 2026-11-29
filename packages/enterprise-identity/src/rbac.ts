import { and, eq } from "drizzle-orm";
import { Context, Effect } from "effect";
import { schema } from "@mattrax/enterprise-core";
import type { EnterpriseDb } from "@mattrax/enterprise-core";
import {
  builtInRolePermissions,
  BUILT_IN_ROLE_LABELS,
  isBuiltInTenantRole,
  PERMISSION_SET,
} from "@mattrax/enterprise-domain";
import type { EnterpriseApiMethod, Permission } from "@mattrax/enterprise-domain";

/** Ambient permission attached by the service proxy to one method invocation. */
export class RequiredPermission extends Context.Service<
  RequiredPermission,
  { readonly permission: Permission; readonly method: string }
>()("@mattrax/enterprise-backend/RequiredPermission") {}

/**
 * Membership of the closed method catalogue. The tables are typed with the
 * contract union, so a misspelled or renamed method fails to compile; the
 * lookup still takes the runtime method string the service proxy supplies.
 */
const methodIn = (table: ReadonlySet<EnterpriseApiMethod>, method: string): boolean =>
  table.has(method as EnterpriseApiMethod);

const DEVICE_READ = new Set<EnterpriseApiMethod>([
  "listDevices",
  "searchDevices",
  "exportDevices",
  "getDevice",
  "listDeviceApplications",
  "listDeviceCommands",
  "listDeviceDeclarations",
  "listDeviceViews",
  "getDeviceHealth",
  "getDeviceActivity",
  "getDeviceHealthSummary",
  "getSoftwareUpdateSummary",
  "getTenantOsPolicy",
  "getOsFleet",
  "getDevicePushHealth",
  "getCredentialHealth",
  "getDeviceEffectivePolicy",
  "getDeviceUsers",
  "listDevicePreRegistrations",
  "listFleetMigrations",
  "getFleetMigration",
  "exportFleetMigration",
  "listAttributes",
  "listEnrollmentQuestions",
  "getPolicyVariables",
  "listDeviceAttributeCollection",
  "listDeviceAppleUsers",
  "listWindowsFailures",
]);

const DEVICE_WRITE = new Set<EnterpriseApiMethod>([
  "patchDevice",
  "deleteDevices",
  "deleteDevicePreRegistration",
  "deleteDevicePreRegistrations",
  "importDevicePreRegistrations",
  "deviceUnenroll",
  "patchTenantOsPolicy",
  "createFleetMigration",
  "deleteFleetMigration",
  "issueFleetMigrationUnenrol",
  "markFleetMigrationUnenrolled",
  "confirmFleetMigrationEntry",
  "revokeDeviceIdentity",
  "setDeviceUsers",
  "createAttribute",
  "patchAttribute",
  "deleteAttribute",
  "setDeviceAttributes",
  "importDeviceAttributes",
  "deviceAppleUserAction",
  "bindAppleUserIdentity",
  "unbindAppleUserIdentity",
]);

const GROUP_READ = new Set<EnterpriseApiMethod>([
  "listGroups",
  "searchGroups",
  "getGroup",
  "getGroupScope",
  "previewGroup",
]);

const GROUP_WRITE = new Set<EnterpriseApiMethod>([
  "createGroup",
  "deleteGroups",
  "patchGroup",
  "patchGroupMembers",
  "syncGroups",
  "duplicateGroup",
]);

const POLICY_READ = new Set<EnterpriseApiMethod>([
  "listPolicies",
  "searchPolicies",
  "getPolicy",
  "getPolicyScope",
  "listPolicyDeployments",
  "getPolicyDeploymentDevices",
  "getPolicyAssignments",
  "downloadPolicyApplication",
]);

const POLICY_WRITE = new Set<EnterpriseApiMethod>([
  "createPolicy",
  "deletePolicies",
  "patchPolicy",
  "rollbackPolicy",
  "uploadPolicyApplication",
  "patchPolicyAssignments",
  "syncPolicies",
  "duplicatePolicy",
]);

const APPLICATION_READ = new Set<EnterpriseApiMethod>([
  "listApplications",
  "searchApplications",
  "getApplication",
  "getApplicationInventory",
  "downloadApplication",
  "downloadApplicationInstaller",
  "searchSoftwareCatalogue",
  "getSoftwareCatalogueTitle",
]);

const APPLICATION_WRITE = new Set<EnterpriseApiMethod>([
  "createApplication",
  "patchApplication",
  "deleteApplications",
  "patchApplicationAssignments",
  "patchApplicationStorefronts",
  "refreshApplicationStorefronts",
  "unlinkApplicationAssignments",
  "installApplication",
  "uninstallApplication",
  "uploadApplication",
  "uploadApplicationInstaller",
  "addSoftwareCatalogueTitle",
]);

const SCRIPT_READ = new Set<EnterpriseApiMethod>([
  "listScripts",
  "getScript",
  "getScriptSettings",
  "getScriptAssignments",
  "listScriptExecutions",
]);

const SCRIPT_WRITE = new Set<EnterpriseApiMethod>([
  "createScript",
  "patchScript",
  "deleteScript",
  "patchScriptSettings",
  "patchScriptAssignments",
  "runScript",
  // "Collect now" queues a manual run, so it needs the same write permission
  // as Run on assigned devices.
  "collectDeviceAttribute",
]);

const RESTRICTED_SOFTWARE_READ = new Set<EnterpriseApiMethod>([
  "listRestrictedSoftware",
  "getRestrictedSoftware",
  "listRestrictedSoftwareViolations",
  "getDeviceRestrictedSoftware",
]);

const RESTRICTED_SOFTWARE_WRITE = new Set<EnterpriseApiMethod>([
  "createRestrictedSoftware",
  "patchRestrictedSoftware",
  "deleteRestrictedSoftware",
  "patchRestrictedSoftwareAssignments",
]);

const DASHBOARD_READ = new Set<EnterpriseApiMethod>([
  "listDashboards",
  "getDashboard",
  "queryDashboard",
  "queryDashboardBatch",
  "listDashboardReports",
  "listDashboardReportRuns",
  "exportDashboardReport",
]);

const DASHBOARD_WRITE = new Set<EnterpriseApiMethod>([
  "createDashboard",
  "patchDashboard",
  "deleteDashboard",
  "createDashboardWidget",
  "patchDashboardWidget",
  "deleteDashboardWidget",
  "patchDashboardLayout",
  "createDashboardReport",
  "patchDashboardReport",
  "deleteDashboardReport",
  "sendDashboardReport",
]);

const ENROLLMENT_READ = new Set<EnterpriseApiMethod>([
  "getTenantEnrollment",
  "getTenantScepCa",
  "listEnrollmentAttempts",
  "getAppleEnrollmentProfile",
  "getAdeEnrollmentProfile",
  "getAppleByodConfig",
]);

const ENROLLMENT_WRITE = new Set<EnterpriseApiMethod>([
  "patchTenantEnrollment",
  "resetTenantEnrollment",
  "rotateTenantScepCa",
  "importTenantScepCa",
  "patchEnrollmentQuestions",
  "patchAppleByodConfig",
  "testAppleByodConfig",
  "confirmAppleByodHardware",
]);

const IDENTITY_READ = new Set<EnterpriseApiMethod>([
  "getSsoConfig",
  "getEntraDirectorySync",
  "getGoogleDirectorySync",
  "listEntraDomains",
  "listScimTokens",
]);

const IDENTITY_WRITE = new Set<EnterpriseApiMethod>([
  "patchSsoConfig",
  "patchEntraDirectorySync",
  "syncEntraDirectory",
  "patchGoogleDirectorySync",
  "putGoogleDirectoryCredentials",
  "deleteGoogleDirectoryCredentials",
  "syncGoogleDirectory",
  "linkDirectoryUserSso",
  "refreshEntraDomains",
  "createScimToken",
  "revokeScimToken",
]);

const MANAGEMENT_READ = new Set<EnterpriseApiMethod>([
  "getAutopilotSettings",
  "listAutopilotDevices",
  "listAutopilotProfiles",
  "getAppleBusinessManager",
  "listAbmDevices",
  "getAbmDevice",
  "getAbmDeviceProfileUrl",
  "getVpp",
  "listVppAssets",
  "listVppAssignments",
  "getTenantAndroid",
  "getApns",
]);

const MANAGEMENT_WRITE = new Set<EnterpriseApiMethod>([
  // Generating a CSR creates/replaces a pending APNs key pair.
  "getApnsCsr",
  "importAutopilotDevices",
  "syncAutopilotDevices",
  "deleteAutopilotDevice",
  "createAutopilotProfile",
  "updateAutopilotProfile",
  "assignAutopilotProfile",
  "uploadAppleBusinessManagerToken",
  "deleteAppleBusinessManagerToken",
  "syncAppleBusinessManager",
  "assignAppleBusinessManagerDevice",
  "uploadVppToken",
  "deleteVppToken",
  "syncVpp",
  "installVppAsset",
  "releaseVppAsset",
  "patchTenantAndroid",
  "createAndroidSignup",
  "syncTenantAndroid",
  "uploadApns",
  "deleteApns",
]);

const WEBHOOK_READ = new Set<EnterpriseApiMethod>([
  "listWebhookEndpoints",
  "listWebhookDeliveries",
  "getWebhookDelivery",
]);

const WEBHOOK_WRITE = new Set<EnterpriseApiMethod>([
  "createWebhookEndpoint",
  "patchWebhookEndpoint",
  "deleteWebhookEndpoint",
  "rotateWebhookSecret",
  "testWebhookEndpoint",
  "replayWebhookDelivery",
]);

const MEMBER_READ = new Set<EnterpriseApiMethod>([
  "listTenantAccounts",
  "listTenantInvitations",
  "getTenantInvitationOptions",
  "getTenantOwnershipTransfer",
]);

const MEMBER_WRITE = new Set<EnterpriseApiMethod>([
  "inviteTenantAccount",
  "cancelTenantInvitation",
  "resendTenantInvitation",
  "patchTenantAccount",
  "patchTenantAccountRoles",
  "addUserGroupMembers",
  // Merging directory people rewrites every edge that scopes policy to them.
  "mergeDirectoryUsers",
  "removeTenantAccount",
  "requestTenantOwnershipTransfer",
]);

const ROLE_READ = new Set<EnterpriseApiMethod>(["listTenantRoles"]);

const ROLE_WRITE = new Set<EnterpriseApiMethod>(["createTenantRole", "patchTenantRole", "deleteTenantRole"]);

const SCOPE_TAG_READ = new Set<EnterpriseApiMethod>(["listScopeTags", "listScopeTagAssignments"]);

const SCOPE_TAG_WRITE = new Set<EnterpriseApiMethod>([
  "createScopeTag",
  "patchScopeTag",
  "deleteScopeTag",
  "setScopeTagAssignments",
]);

const EXPLICIT = {
  getTenant: "tenant.read",
  // The overview checklist is an aggregate read of data this role may already
  // see. Dismissing it is a personal preference, not a tenant change, so a
  // read-only member can still hide their own card.
  getTenantOnboarding: "tenant.read",
  patchTenantOnboarding: "tenant.read",
  // Tenant security settings are tenant-wide, not a device or member surface.
  getTenantSecurity: "tenant.read",
  patchTenantSecurity: "tenant.write",
  // Approving a break-glass recovery grants account access to this tenant, so
  // it stays behind the tenant write permission and the handler's step-up.
  approveAccountRecovery: "tenant.write",
  // Assigning a member's scope tags changes what that member can reach. The
  // handler also requires members.write; the method permission keeps a custom
  // role from reaching the handler through the old tenant.write fallback.
  setMemberScopeTags: "members.write",
  // The FileVault escrow certificate is tenant configuration. Reading it is a
  // tenant read; replacing the key pair is a tenant write.
  getAppleFdeEscrowKey: "tenant.read",
  generateAppleFdeEscrowKey: "tenant.write",
  uploadAppleFdeEscrowKey: "tenant.write",
  // Directory lists expose member names and email addresses, so they need the
  // same permission as the member list rather than plain tenant read.
  listDirectory: "members.read",
  listUsers: "members.read",
  // The detail view is the same directory data plus (permission-filtered)
  // device and policy sections, so the directory permission gates the read.
  getUser: "members.read",
  // Merge candidates and the dry run expose the same directory rows as the
  // detail view. The merge itself folds people together, so it needs write.
  listUserMergeCandidates: "members.read",
  previewDirectoryUserMerge: "members.read",
  search: "tenant.read",
  patchTenant: "tenant.write",
  deleteTenant: "tenant.delete",
  exportTenant: "tenant.export",
  importTenant: "tenant.import",
  exportTenantCutover: "tenant.export",
  previewTenantCutover: "tenant.import",
  importTenantCutover: "tenant.import",
  getTenantCutoverPreflight: "tenant.export",
  runTenantBackup: "backups.write",
  listTenantBackups: "backups.read",
  downloadTenantBackup: "backups.read",
  pinTenantBackup: "backups.write",
  unpinTenantBackup: "backups.write",
  deleteTenantBackup: "backups.write",
  restoreTenantBackup: "backups.write",
  previewTenantBackupRestore: "backups.write",
  restoreTenantBackupFromUpload: "backups.write",
  listAuditLog: "audit.read",
  searchAuditLog: "audit.read",
  exportAuditLog: "audit.read",
  recordMcpActivity: "audit.read",
  storageUsage: "tenant.read",
  billing: "billing.read",
  billingPortal: "billing.write",
  billingCheckout: "billing.write",
  billingInvoices: "billing.read",
  deviceAction: "devices.command",
  // Members without manage-devices rights still curate their own private
  // views. The handler enforces the extra `devices.write` gate when a view is
  // published to the tenant or a tenant view is edited.
  createDeviceView: "devices.read",
  patchDeviceView: "devices.read",
  deleteDeviceView: "devices.read",
  setDefaultDeviceView: "devices.read",
  getDeviceRecoveryKey: "devices.recovery_key",
  // Managed-admin passwords and Activation Lock bypass codes are device
  // secrets: reading them is as sensitive as the recovery key.
  getDeviceLocalAdmin: "devices.recovery_key",
  getDeviceActivationLockBypassCode: "devices.recovery_key",
  // Windows LAPS and BitLocker material use the same reveal permission and a
  // mandatory reason; the handlers also require a fresh step-up.
  getDeviceLapsPassword: "devices.recovery_key",
  revealDeviceBitlockerKey: "devices.recovery_key",
  // BitLocker and LAPS metadata contains no secret, but it is device security
  // state rather than ordinary inventory.
  getDeviceWindowsSecurity: "devices.read",
  listDeviceDiagnostics: "devices.read",
  downloadDeviceDiagnostics: "devices.command",
  // A handover archive contains every escrowed secret a device has, so it has
  // its own permission instead of riding on devices.write or recovery_key.
  createDeviceHandover: "devices.handover",
  downloadDeviceHandover: "devices.handover",
  // The impact read returns presence metadata only, the same data the device
  // detail page already exposes.
  deviceHandoverImpact: "devices.read",
  // Four-eyes approvals. Reading the queue exposes destructive intent and who
  // is deciding it, so it is not part of the read-only member baseline. A
  // requester also needs read access to see and cancel their own request.
  listApprovalPolicies: "approvals.read",
  createApprovalPolicy: "approvals.write",
  patchApprovalPolicy: "approvals.write",
  deleteApprovalPolicy: "approvals.write",
  // A requester can always list their own requests and cancel one without
  // holding the queue permission. The handlers enforce that restriction: the
  // method falls back to tenant.read, which every member already needs.
  listApprovalRequests: "tenant.read",
  getApprovalRequest: "tenant.read",
  approveApprovalRequest: "approvals.write",
  rejectApprovalRequest: "approvals.write",
  cancelApprovalRequest: "tenant.read",
} satisfies Partial<Record<EnterpriseApiMethod, Permission>>;

const EXPLICIT_PERMISSIONS = new Map(Object.entries(EXPLICIT));

/**
 * Account-scoped endpoints. These authenticate the caller but never resolve a
 * tenant membership, so no tenant permission applies and a custom role cannot
 * gain access to them by name. `bootstrap` is the SSR shell read: it returns
 * only the caller's own account and memberships.
 */
const ACCOUNT_METHODS = new Set<EnterpriseApiMethod>([
  "bootstrap",
  // The MCP gateway's identity + allowed-method lookup. It is authenticated by
  // the same bearer credential as the MCP call; tenant authorisation still
  // happens on every method that resolves a tenant.
  "mcpContext",
  // Policy-editor helpers. They parse a caller-supplied profile for display
  // and never resolve a tenant, so they are authenticated account endpoints
  // rather than tenant-permission-gated ones.
  "extractMobileconfig",
  "previewMobileconfig",
  // Account settings, sessions, credentials and step-up ceremonies. These
  // resolve the caller's account, not a tenant membership, so a tenant role
  // cannot grant or widen them. Superadmin checks remain in the handlers.
  "me",
  "updateMe",
  "getAccountDeletion",
  "deleteMe",
  "listAccountSessions",
  "listLoginAttempts",
  "revokeAccountSession",
  "revokeAllAccountSessions",
  "searchAccountAuditLog",
  "exportAccountAuditLog",
  "requestAccountRecovery",
  "verifyAccountRecovery",
  "cancelEmailChange",
  "listTenants",
  "createTenant",
  "listAdminAccounts",
  "patchAdminAccountSuperadmin",
  "requestEmailVerification",
  "requestRegistrationCode",
  "verifyRegistrationCode",
  "verifyEmail",
  "requestEmailChange",
  "verifyEmailChange",
  "listApiTokens",
  "listMcpConnections",
  "revokeMcpConnection",
  "createApiToken",
  "revokeApiToken",
  "removeAccountPasskey",
  "stepUpMethods",
  "stepUpTotp",
  "beginStepUpPasskey",
  "completeStepUpPasskey",
]);

export const isAccountMethod = (method: string): boolean => methodIn(ACCOUNT_METHODS, method);

/**
 * Endpoints that resolve no tenant membership. They are either account-scoped
 * or deliberately public/token-bound, so `requireTenant` must not apply a
 * tenant permission. Keep this list explicit: a new tenant method that is not
 * mapped below fails closed instead of inheriting the coarse tenant fallback.
 */
const PUBLIC_METHODS = new Set<EnterpriseApiMethod>([
  // Public invitations: accepting and previewing are token-bound and gated by
  // the caller layer's rate limit instead of a tenant membership.
  "acceptInvitation",
  "previewInvitation",
  "acceptTenantOwnershipTransfer",
  "previewTenantOwnershipTransfer",
  // A target may decline without member-management rights; the handler still
  // enforces requester/target/owner before touching the row.
  "cancelTenantOwnershipTransfer",
  "getEnrollment",
  "submitEnrollmentAnswers",
  // Public BYOD discovery and the token-bound enrollment/ADE/agent surfaces.
  // Each verifies its own credential, device signature or bearer token in the
  // handler before touching tenant data.
  "appleByodDiscovery",
  "getAppleByodEnrollmentProfile",
  "enrollAdeDevice",
  "syncScriptAgent",
  "reportScriptAgentResult",
  "reportRestrictedSoftwareAgentResult",
  "reportWindowsActivation",
  "uploadWindowsDiagnostics",
]);

/**
 * Methods that deliberately resolve no tenant membership. Kept separate from
 * account methods so the exhaustive matrix can tell "public by design" apart
 * from "forgot to classify".
 */
export const isPublicMethod = (method: string): boolean => methodIn(PUBLIC_METHODS, method);

/**
 * Permission returned for a method with no resource mapping. It is not part of
 * the catalogue, so neither a built-in role nor a custom role can hold it: an
 * endpoint added without a mapping is denied until the mapping is added.
 */
export const UNMAPPED_METHOD_PERMISSION = "tenant.unmapped" as Permission;

export const permissionForMethod = (method: string): Permission | undefined => {
  if (methodIn(ACCOUNT_METHODS, method)) return undefined;

  const explicit = EXPLICIT_PERMISSIONS.get(method);

  if (explicit) return explicit;

  if (methodIn(DEVICE_READ, method)) return "devices.read";

  if (methodIn(DEVICE_WRITE, method)) return "devices.write";

  if (methodIn(GROUP_READ, method)) return "groups.read";

  if (methodIn(GROUP_WRITE, method)) return "groups.write";

  if (methodIn(POLICY_READ, method)) return "policies.read";

  if (methodIn(POLICY_WRITE, method)) return "policies.write";

  if (methodIn(APPLICATION_READ, method)) return "applications.read";

  if (methodIn(APPLICATION_WRITE, method)) return "applications.write";

  if (methodIn(SCRIPT_READ, method)) return "scripts.read";

  if (methodIn(SCRIPT_WRITE, method)) return "scripts.write";

  if (methodIn(RESTRICTED_SOFTWARE_READ, method)) return "restricted_software.read";

  if (methodIn(RESTRICTED_SOFTWARE_WRITE, method)) return "restricted_software.write";

  if (methodIn(DASHBOARD_READ, method)) return "dashboards.read";

  if (methodIn(DASHBOARD_WRITE, method)) return "dashboards.write";

  if (methodIn(ENROLLMENT_READ, method)) return "enrollment.read";

  if (methodIn(ENROLLMENT_WRITE, method)) return "enrollment.write";

  if (methodIn(IDENTITY_READ, method)) return "identity.read";

  if (methodIn(IDENTITY_WRITE, method)) return "identity.write";

  if (methodIn(MANAGEMENT_READ, method)) return "management.read";

  if (methodIn(MANAGEMENT_WRITE, method)) return "management.write";

  if (methodIn(WEBHOOK_READ, method)) return "webhooks.read";

  if (methodIn(WEBHOOK_WRITE, method)) return "webhooks.write";

  if (methodIn(MEMBER_READ, method)) return "members.read";

  if (methodIn(MEMBER_WRITE, method)) return "members.write";

  if (methodIn(ROLE_READ, method)) return "roles.read";

  if (methodIn(ROLE_WRITE, method)) return "roles.write";

  if (methodIn(SCOPE_TAG_READ, method)) return "scope_tags.read";

  if (methodIn(SCOPE_TAG_WRITE, method)) return "scope_tags.write";

  if (methodIn(PUBLIC_METHODS, method)) return undefined;

  // Fail closed. The exhaustive permission-matrix test keeps every known
  // service method mapped, so this is only reached by a method that was added
  // without its resource permission.
  return UNMAPPED_METHOD_PERMISSION;
};

const rolesOf = (role: string) =>
  role
    .split(",")
    .map((item) => item.trim())
    .filter(Boolean);

/** Legacy memberships may carry several comma-separated built-in roles. */
export const hasOwnerRole = (role: string) => rolesOf(role).includes("owner");

type OwnerCandidate = {
  readonly role: string;
  readonly customRoleId?: string | null;
};

/**
 * Owner authority comes only from the built-in owner role. A member assigned a
 * custom role is a delegation, so it must never count as an owner even when the
 * legacy `member.role` column still contains `owner`.
 */
export const isBuiltInOwnerMember = (member: OwnerCandidate) =>
  member.customRoleId == null && hasOwnerRole(member.role);

export type ResolvedTenantRole = {
  readonly roleName: string;
  readonly roleKey: string;
  readonly roleKind: "built-in" | "custom";
  readonly roleId: string | null;
  readonly permissions: ReadonlySet<Permission>;
};

type MemberRole = {
  readonly role: string;
  readonly organizationId: string;
  readonly customRoleId?: string | null;
};

export const resolveTenantRole = (
  db: EnterpriseDb,
  member: MemberRole,
): Effect.Effect<ResolvedTenantRole, unknown, never> =>
  Effect.gen(function* () {
    if (member.customRoleId) {
      const role = yield* db.query.tenantRole.findFirst({
        where: { id: member.customRoleId, organizationId: member.organizationId },
      });

      if (role) return resolveTenantRoleFrom(member, role);
    }

    return resolveTenantRoleFrom(member);
  });

type CustomRoleRow = {
  readonly id: string;
  readonly name: string;
  readonly permissions: unknown;
};

/**
 * Resolve a membership's effective role from rows the caller already loaded.
 *
 * Tenant resolution reads the member, organisation and (for custom roles) the
 * role row anyway, so accepting them here avoids a second query per request
 * while keeping the permission derivation in one place.
 */
export const resolveTenantRoleFrom = (
  member: MemberRole,
  customRole?: CustomRoleRow | null,
): ResolvedTenantRole => {
  if (member.customRoleId && customRole) {
    const permissions = Array.isArray(customRole.permissions) ? customRole.permissions : [];

    return {
      roleName: customRole.name,
      roleKey: customRole.id,
      roleKind: "custom" as const,
      roleId: customRole.id,
      permissions: new Set(
        permissions.filter((permission): permission is Permission =>
          PERMISSION_SET.has(permission),
        ),
      ),
    };
  }

  return {
    roleName: member.role
      .split(",")
      .map((raw) => {
        const part = raw.trim();

        return isBuiltInTenantRole(part) ? BUILT_IN_ROLE_LABELS[part] : part;
      })
      .join(", "),
    roleKey: member.role,
    roleKind: "built-in" as const,
    roleId: null,
    permissions: builtInRolePermissions(member.role),
  };
};

export type TenantAccess = {
  readonly member: typeof schema.member.$inferSelect;
  readonly organization: typeof schema.organization.$inferSelect;
  readonly role: ResolvedTenantRole;
  /**
   * Scope tags this membership may reach. Empty means unscoped (tenant-wide),
   * which is the upgrade default and the effective state for every built-in
   * owner regardless of rows.
   */
  readonly scopeTagIds: ReadonlyArray<string>;
};

/**
 * True when the membership is not narrowed to specific tags. Owners are always
 * unscoped so a tenant cannot lock itself out by tagging its owner.
 */
export const isUnscopedMember = (
  member: OwnerCandidate,
  scopeTagIds: ReadonlyArray<string>,
): boolean => isBuiltInOwnerMember(member) || scopeTagIds.length === 0;

/**
 * Load a caller's membership, organisation and effective role in one query.
 *
 * Every tenant-scoped endpoint needs all three before it can authorise the
 * request. Reading them separately cost three sequential round trips on the
 * request path, which dominates a dashboard load at production database
 * latency. A custom role's row is joined rather than fetched afterwards, so the
 * query count stays at one for both built-in and custom roles.
 */
export const loadTenantAccess = (
  db: EnterpriseDb,
  accountId: string,
  organizationId: string,
): Effect.Effect<TenantAccess | undefined, unknown, never> =>
  Effect.gen(function* () {
    const rows = yield* db
      .select({
        member: schema.member,
        organization: schema.organization,
        customRole: {
          id: schema.tenantRole.id,
          name: schema.tenantRole.name,
          permissions: schema.tenantRole.permissions,
        },
        scopeTagId: schema.memberScopeTag.tagId,
      })
      .from(schema.member)
      .innerJoin(schema.organization, eq(schema.organization.id, schema.member.organizationId))
      .leftJoin(
        schema.tenantRole,
        and(
          eq(schema.tenantRole.id, schema.member.customRoleId),
          eq(schema.tenantRole.organizationId, schema.member.organizationId),
        ),
      )
      .leftJoin(
        schema.memberScopeTag,
        and(
          eq(schema.memberScopeTag.memberId, schema.member.id),
          eq(schema.memberScopeTag.organizationId, schema.member.organizationId),
        ),
      )
      .where(
        and(
          eq(schema.member.accountId, accountId),
          eq(schema.member.organizationId, organizationId),
        ),
      );

    const row = rows[0];

    if (!row) return undefined;

    // The scope-tag join duplicates the membership once per allowed tag, so
    // collapse the rows here instead of issuing a second query. Keeping this to
    // one round trip matters: it runs on every tenant request.
    const scopeTagIds = [
      ...new Set(
        rows
          .map((entry: { scopeTagId?: string | null }) => entry.scopeTagId)
          .filter((tagId): tagId is string => typeof tagId === "string" && tagId.length > 0),
      ),
    ];

    return {
      member: row.member,
      organization: row.organization,
      role: resolveTenantRoleFrom(row.member, row.customRole?.id ? row.customRole : undefined),
      scopeTagIds,
    };
  });

/** Normalise the JSON array stored on a role, dropping unknown permissions. */
export const normalizePermissions = (input: ReadonlyArray<string>): Permission[] =>
  [...new Set(input)].filter((permission): permission is Permission =>
    PERMISSION_SET.has(permission),
  );
