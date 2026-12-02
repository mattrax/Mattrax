import type { RouteParam } from "./transport";
import { ME_QUERY_KEY } from "~/lib/me-keys";
import { resolveTenantId } from "~/lib/tenant";
import type {
  ApplicationInventoryQuery,
  ApplicationSearchQuery,
  CatalogueSearchQuery,
  AuditSearchQuery,
  DeviceSearchQuery,
  DashboardQueryRequest,
  DirectoryGroupSearchQuery,
  Entity,
  GroupSearchQuery,
  PolicySearchQuery,
  ApprovalRequestQuery,
  UserSearchQuery,
} from "@mattrax/enterprise-domain/client";

export const keyTenant = (tenantId: RouteParam) =>
  tenantId ? (resolveTenantId(tenantId) ?? tenantId) : "";

export const enterpriseKeys = {
  me: () => ME_QUERY_KEY,
  accountDeletion: () => ["enterprise", "account-deletion"] as const,
  tenants: () => ["enterprise", "tenants"] as const,
  tenant: (tenantId: RouteParam) => ["enterprise", "tenant", keyTenant(tenantId)] as const,
  backups: (tenantId: RouteParam) => ["enterprise", "backups", keyTenant(tenantId)] as const,
  /** Every cached list of one entity, ignoring any group filter. */
  listPrefix: (tenantId: RouteParam, entity: Entity) =>
    ["enterprise", "list", keyTenant(tenantId), entity] as const,
  list: (tenantId: RouteParam, entity: Entity, group?: string) =>
    ["enterprise", "list", keyTenant(tenantId), entity, group ?? ""] as const,
  summaryPrefix: (tenantId: RouteParam) =>
    ["enterprise", "entity-summary", keyTenant(tenantId)] as const,
  entitySummaryPrefix: (tenantId: RouteParam, entity: Entity) =>
    [...enterpriseKeys.summaryPrefix(tenantId), entity] as const,
  entitySummary: (tenantId: RouteParam, entity: Entity, id: RouteParam) =>
    [...enterpriseKeys.entitySummaryPrefix(tenantId, entity), id ?? ""] as const,
  /** Every cached page of one entity's server-paginated list. */
  entitySearchPrefix: (tenantId: RouteParam, entity: Entity | "application") =>
    ["enterprise", "entity-search", keyTenant(tenantId), entity] as const,
  entitySearch: (
    tenantId: RouteParam,
    entity: Entity | "application",
    query: GroupSearchQuery | PolicySearchQuery | ApplicationSearchQuery = {},
  ) => ["enterprise", "entity-search", keyTenant(tenantId), entity, query] as const,
  /** Every cached device search for a tenant, ignoring the active filters. */
  deviceSearchPrefix: (tenantId: RouteParam) =>
    ["enterprise", "device-search", keyTenant(tenantId)] as const,
  deviceSearch: (tenantId: RouteParam, query: DeviceSearchQuery = {}) =>
    ["enterprise", "device-search", keyTenant(tenantId), query] as const,
  /** One bounded group page for the device Scope panel; not the infinite table key. */
  deviceGroupScopeDirectory: (tenantId: RouteParam) =>
    ["enterprise", "device-group-scope-directory", keyTenant(tenantId)] as const,
  userSearchPrefix: (tenantId: RouteParam) =>
    ["enterprise", "user-search", keyTenant(tenantId)] as const,
  userSearch: (tenantId: RouteParam, query: UserSearchQuery = {}) =>
    ["enterprise", "user-search", keyTenant(tenantId), query] as const,
  directoryGroupSearchPrefix: (tenantId: RouteParam) =>
    ["enterprise", "directory-group-search", keyTenant(tenantId)] as const,
  directoryGroupSearch: (tenantId: RouteParam, query: DirectoryGroupSearchQuery = {}) =>
    ["enterprise", "directory-group-search", keyTenant(tenantId), query] as const,
  deviceViews: (tenantId: RouteParam) =>
    ["enterprise", "device-views", keyTenant(tenantId)] as const,
  deviceHealth: (tenantId: RouteParam, id: RouteParam) =>
    ["enterprise", "device-health", keyTenant(tenantId), id ?? ""] as const,
  deviceHealthSummary: (tenantId: RouteParam) =>
    ["enterprise", "device-health-summary", keyTenant(tenantId)] as const,
  osPolicy: (tenantId: RouteParam) => ["enterprise", "os-policy", keyTenant(tenantId)] as const,
  windowsUpdatePolicy: (tenantId: RouteParam) =>
    ["enterprise", "windows-update-policy", keyTenant(tenantId)] as const,
  osFleet: (tenantId: RouteParam) => ["enterprise", "os-fleet", keyTenant(tenantId)] as const,
  devicePushHealth: (tenantId: RouteParam) =>
    ["enterprise", "device-push-health", keyTenant(tenantId)] as const,
  windowsFailures: (tenantId: RouteParam, deviceId?: string) =>
    ["enterprise", "windows-failures", keyTenant(tenantId), deviceId ?? "tenant"] as const,
  deviceActivity: (tenantId: RouteParam, id: RouteParam) =>
    ["enterprise", "device-activity", keyTenant(tenantId), id ?? ""] as const,
  deviceCommands: (tenantId: RouteParam, id: RouteParam) =>
    [...enterpriseKeys.item(tenantId, "device", id), "commands"] as const,
  deviceWindowsSecurity: (tenantId: RouteParam, id: RouteParam) =>
    ["enterprise", "windows-security", keyTenant(tenantId), id ?? ""] as const,
  securityOverview: (tenantId: RouteParam) =>
    ["enterprise", "security-overview", keyTenant(tenantId)] as const,
  securityEvents: (
    tenantId: RouteParam,
    query: {
      severity?: string;
      action?: string;
      deviceId?: string;
      limit?: number;
    } = {},
  ) => ["enterprise", "security-events", keyTenant(tenantId), query] as const,
  deviceSecurity: (tenantId: RouteParam, id: RouteParam) =>
    ["enterprise", "device-security", keyTenant(tenantId), id ?? ""] as const,
  deviceWindowsDiagnostics: (tenantId: RouteParam, id: RouteParam) =>
    ["enterprise", "windows-diagnostics", keyTenant(tenantId), id ?? ""] as const,
  accountSessions: () => ["enterprise", "account-sessions"] as const,
  credentialHealth: (tenantId: RouteParam) =>
    ["enterprise", "credential-health", keyTenant(tenantId)] as const,
  item: (tenantId: RouteParam, entity: Entity, id: RouteParam) =>
    ["enterprise", "item", keyTenant(tenantId), entity, id ?? ""] as const,
  accounts: (tenantId: RouteParam) =>
    ["enterprise", "tenant-accounts", keyTenant(tenantId)] as const,
  roles: (tenantId: RouteParam) => ["enterprise", "tenant-roles", keyTenant(tenantId)] as const,
  approvalPolicies: (tenantId: RouteParam) =>
    ["enterprise", "approval-policies", keyTenant(tenantId)] as const,
  approvalRequests: (tenantId: RouteParam, query: ApprovalRequestQuery = {}) =>
    ["enterprise", "approval-requests", keyTenant(tenantId), query] as const,
  invitations: (tenantId: RouteParam) =>
    ["enterprise", "tenant-invitations", keyTenant(tenantId)] as const,
  invitationOptions: (tenantId: RouteParam) =>
    ["enterprise", "tenant-invitation-options", keyTenant(tenantId)] as const,
  ownershipTransfer: (tenantId: RouteParam) =>
    ["enterprise", "tenant-ownership-transfer", keyTenant(tenantId)] as const,
  apns: (tenantId: RouteParam) => ["enterprise", "apns", keyTenant(tenantId)] as const,
  apnsIdentity: (tenantId: RouteParam) =>
    ["enterprise", "apns-identity", keyTenant(tenantId)] as const,
  android: (tenantId: RouteParam) => ["enterprise", "android", keyTenant(tenantId)] as const,
  abm: (tenantId: RouteParam) => ["enterprise", "abm", keyTenant(tenantId)] as const,
  asm: (tenantId: RouteParam) => ["enterprise", "asm", keyTenant(tenantId)] as const,
  asmDevices: (tenantId: RouteParam) => ["enterprise", "asm-devices", keyTenant(tenantId)] as const,
  asmDevice: (tenantId: RouteParam, serial: RouteParam) =>
    ["enterprise", "asm-device", keyTenant(tenantId), serial ?? ""] as const,
  abmDevices: (tenantId: RouteParam) => ["enterprise", "abm-devices", keyTenant(tenantId)] as const,
  abmDevice: (tenantId: RouteParam, serial: RouteParam) =>
    ["enterprise", "abm-device", keyTenant(tenantId), serial ?? ""] as const,
  vpp: (tenantId: RouteParam) => ["enterprise", "vpp", keyTenant(tenantId)] as const,
  vppAssets: (tenantId: RouteParam) => ["enterprise", "vpp-assets", keyTenant(tenantId)] as const,
  vppFleet: (tenantId: RouteParam) => ["enterprise", "vpp-fleet", keyTenant(tenantId)] as const,
  vppAssignments: (tenantId: RouteParam) =>
    ["enterprise", "vpp-assignments", keyTenant(tenantId)] as const,
  storageUsage: (tenantId: RouteParam) =>
    ["enterprise", "storage-usage", keyTenant(tenantId)] as const,
  billing: (tenantId: RouteParam) => ["enterprise", "billing", keyTenant(tenantId)] as const,
  billingInvoices: (tenantId: RouteParam) =>
    ["enterprise", "billing-invoices", keyTenant(tenantId)] as const,
  enrollment: (tenantId: RouteParam) => ["enterprise", "enrollment", keyTenant(tenantId)] as const,
  appleByod: (tenantId: RouteParam) => ["enterprise", "apple-byod", keyTenant(tenantId)] as const,
  scepCa: (tenantId: RouteParam) => ["enterprise", "scep-ca", keyTenant(tenantId)] as const,
  enrollmentAttempts: (tenantId: RouteParam, limit = 50) =>
    ["enterprise", "enrollment-attempts", keyTenant(tenantId), limit] as const,
  devicePreRegistrations: (tenantId: RouteParam) =>
    ["enterprise", "device-pre-registrations", keyTenant(tenantId)] as const,
  attributes: (tenantId: RouteParam) => ["enterprise", "attributes", keyTenant(tenantId)] as const,
  deviceAttributeCollection: (tenantId: RouteParam, deviceId: RouteParam) =>
    ["enterprise", "attributes", "collection", keyTenant(tenantId), deviceId] as const,
  enrollmentQuestions: (tenantId: RouteParam) =>
    ["enterprise", "enrollment-questions", keyTenant(tenantId)] as const,
  policyVariables: (tenantId: RouteParam) =>
    ["enterprise", "policy-variables", keyTenant(tenantId)] as const,
  search: (tenantId: RouteParam, term: string, limit = 30) =>
    ["enterprise", "search", keyTenant(tenantId), term, limit] as const,
  mcpConnections: () => ["enterprise", "mcp-connections"] as const,
  dashboards: (tenantId: RouteParam) => ["enterprise", "dashboards", keyTenant(tenantId)] as const,
  sidebarPreference: (tenantId: RouteParam) =>
    ["enterprise", "sidebar-preference", keyTenant(tenantId)] as const,
  /** The single overview response: dashboard, widgets and health rollups. */
  overview: (tenantId: RouteParam) => ["enterprise", "overview", keyTenant(tenantId)] as const,
  onboarding: (tenantId: RouteParam) => ["enterprise", "onboarding", keyTenant(tenantId)] as const,
  selfServiceEntry: (tenantSlug: string, accountId = "") =>
    ["enterprise", "self-service-entry", tenantSlug, accountId] as const,
  selfServiceEntryApproval: (tenantSlug: string, approvalId: string) =>
    ["enterprise", "self-service-entry-approval", tenantSlug, approvalId] as const,
  selfServicePortal: (tenantId: RouteParam) =>
    ["enterprise", "self-service", keyTenant(tenantId)] as const,
  selfServiceAdmin: (tenantId: RouteParam) =>
    ["enterprise", "self-service-admin", keyTenant(tenantId)] as const,
  dashboard: (tenantId: RouteParam, id: RouteParam) =>
    ["enterprise", "dashboard", keyTenant(tenantId), id ?? ""] as const,
  dashboardQuery: (tenantId: RouteParam, request: DashboardQueryRequest) =>
    ["enterprise", "dashboard-query", keyTenant(tenantId), request] as const,
  dashboardQueryBatch: (tenantId: RouteParam, requests: ReadonlyArray<DashboardQueryRequest>) =>
    ["enterprise", "dashboard-query-batch", keyTenant(tenantId), requests] as const,
  dashboardReports: (tenantId: RouteParam, dashboardId: RouteParam) =>
    ["enterprise", "dashboard-reports", keyTenant(tenantId), dashboardId ?? ""] as const,
  dashboardReportRuns: (tenantId: RouteParam, dashboardId: RouteParam, reportId: RouteParam) =>
    [
      "enterprise",
      "dashboard-report-runs",
      keyTenant(tenantId),
      dashboardId ?? "",
      reportId ?? "",
    ] as const,
  auditLog: (tenantId: RouteParam) => ["enterprise", "audit-log", keyTenant(tenantId)] as const,
  accountActivity: (query: AuditSearchQuery = {}) =>
    ["enterprise", "account-activity", query] as const,
  loginAttempts: (accountId: string | undefined) =>
    ["enterprise", "login-attempts", accountId ?? ""] as const,
  tenantSecurity: (tenantId: RouteParam) =>
    ["enterprise", "tenant-security", keyTenant(tenantId)] as const,
  auditSearch: (tenantId: RouteParam, query: AuditSearchQuery = {}) =>
    ["enterprise", "audit-search", keyTenant(tenantId), query] as const,
  scim: (tenantId: RouteParam) => ["enterprise", "scim", keyTenant(tenantId)] as const,
  webhooks: (tenantId: RouteParam) => ["enterprise", "webhooks", keyTenant(tenantId)] as const,
  webhookDeliveries: (
    tenantId: RouteParam,
    webhookId: RouteParam,
    filters: { event?: string; status?: "succeeded" | "failed" } = {},
  ) =>
    [
      "enterprise",
      "webhook-deliveries",
      keyTenant(tenantId),
      webhookId ?? "",
      filters.event ?? "",
      filters.status ?? "",
    ] as const,
  sso: (tenantId: RouteParam) => ["enterprise", "sso", keyTenant(tenantId)] as const,
  applications: (tenantId: RouteParam) =>
    ["enterprise", "applications", keyTenant(tenantId)] as const,
  softwareCatalogue: (tenantId: RouteParam, query: CatalogueSearchQuery = {}) =>
    ["enterprise", "software-catalogue", keyTenant(tenantId), query] as const,
  softwareCatalogueTitle: (tenantId: RouteParam, titleId: RouteParam) =>
    ["enterprise", "software-catalogue", keyTenant(tenantId), "title", titleId ?? ""] as const,
  softwareCataloguePrefix: (tenantId: RouteParam) =>
    ["enterprise", "software-catalogue", keyTenant(tenantId)] as const,
  applicationCompliance: (tenantId: RouteParam, applicationId: string) =>
    ["enterprise", "application-compliance", keyTenant(tenantId), applicationId] as const,
  softwareCompliance: (tenantId: RouteParam) =>
    ["enterprise", "software-compliance", keyTenant(tenantId)] as const,
  applicationInventory: (tenantId: RouteParam, query: ApplicationInventoryQuery = {}) =>
    ["enterprise", "application-inventory", keyTenant(tenantId), query] as const,
  deviceApplications: (tenantId: RouteParam, id: RouteParam) =>
    ["enterprise", "device-applications", keyTenant(tenantId), id ?? ""] as const,
  deviceRecoveryKey: (tenantId: RouteParam, id: RouteParam) =>
    ["enterprise", "device-recovery-key", keyTenant(tenantId), id ?? ""] as const,
  application: (tenantId: RouteParam, id: RouteParam) =>
    ["enterprise", "application", keyTenant(tenantId), id ?? ""] as const,
  scripts: (tenantId: RouteParam) => ["enterprise", "scripts", keyTenant(tenantId)] as const,
  patchPolicies: (tenantId: RouteParam) =>
    ["enterprise", "patch-policies", keyTenant(tenantId)] as const,
  patchPolicy: (tenantId: RouteParam, id: RouteParam) =>
    ["enterprise", "patch-policy", keyTenant(tenantId), id ?? ""] as const,
  devicePatchStatus: (tenantId: RouteParam, id: RouteParam) =>
    ["enterprise", "device-patch-status", keyTenant(tenantId), id ?? ""] as const,
  restrictedSoftware: (tenantId: RouteParam) =>
    ["enterprise", "restricted-software", keyTenant(tenantId)] as const,
  restrictedSoftwareRule: (tenantId: RouteParam, id: RouteParam) =>
    ["enterprise", "restricted-software-rule", keyTenant(tenantId), id ?? ""] as const,
  restrictedSoftwareViolations: (
    tenantId: RouteParam,
    query: { status?: string; platform?: string; ruleId?: string } = {},
  ) =>
    [
      "enterprise",
      "restricted-software-violations",
      keyTenant(tenantId),
      query.status ?? "",
      query.platform ?? "",
      query.ruleId ?? "",
    ] as const,
  deviceRestrictedSoftware: (tenantId: RouteParam, id: RouteParam) =>
    ["enterprise", "device-restricted-software", keyTenant(tenantId), id ?? ""] as const,
  fleetMigrations: (tenantId: RouteParam) =>
    ["enterprise", "fleet-migrations", keyTenant(tenantId)] as const,
  fleetMigration: (tenantId: RouteParam, migrationId: RouteParam) =>
    ["enterprise", "fleet-migration", keyTenant(tenantId), migrationId ?? ""] as const,
  script: (tenantId: RouteParam, id: RouteParam) =>
    ["enterprise", "script", keyTenant(tenantId), id ?? ""] as const,
  scriptAssignments: (tenantId: RouteParam, id: RouteParam) =>
    ["enterprise", "script-assignments", keyTenant(tenantId), id ?? ""] as const,
  scriptExecutions: (tenantId: RouteParam, id: RouteParam, deviceId?: string) =>
    ["enterprise", "script-executions", keyTenant(tenantId), id ?? "", deviceId ?? ""] as const,
  policyAssignments: (tenantId: RouteParam, id: RouteParam) =>
    ["enterprise", "policy-assignments", keyTenant(tenantId), id ?? ""] as const,
  policyScope: (tenantId: RouteParam, id: RouteParam) =>
    ["enterprise", "policy-scope", keyTenant(tenantId), id ?? ""] as const,
  policyDeployment: (
    tenantId: RouteParam,
    id: RouteParam,
    version: string | number,
    limit = 50,
    offset = 0,
  ) =>
    [
      "enterprise",
      "policy-deployment",
      keyTenant(tenantId),
      id ?? "",
      String(version),
      limit,
      offset,
    ] as const,
  groupScope: (tenantId: RouteParam, id: RouteParam) =>
    ["enterprise", "group-scope", keyTenant(tenantId), id ?? ""] as const,
  deviceEffectivePolicy: (tenantId: RouteParam, id: RouteParam) =>
    ["enterprise", "device-effective-policy", keyTenant(tenantId), id ?? ""] as const,
  directory: (tenantId: RouteParam) => ["enterprise", "directory", keyTenant(tenantId)] as const,
  users: (tenantId: RouteParam) => ["enterprise", "users", keyTenant(tenantId)] as const,
  user: (tenantId: RouteParam, userId: RouteParam) =>
    ["enterprise", "user", keyTenant(tenantId), userId ?? ""] as const,
  userMergeCandidates: (tenantId: RouteParam, userId: RouteParam) =>
    ["enterprise", "user-merge-candidates", keyTenant(tenantId), userId ?? ""] as const,
  userMergePreview: (tenantId: RouteParam, userId: RouteParam, sourceIds: ReadonlyArray<string>) =>
    [
      "enterprise",
      "user-merge-preview",
      keyTenant(tenantId),
      userId ?? "",
      [...sourceIds].sort().join(","),
    ] as const,
  deviceUsers: (tenantId: RouteParam, id: RouteParam) =>
    ["enterprise", "device-users", keyTenant(tenantId), id ?? ""] as const,
  deviceAppleUsers: (tenantId: RouteParam, id: RouteParam) =>
    ["enterprise", "device-apple-users", keyTenant(tenantId), id ?? ""] as const,
  entraCompliance: (tenantId: RouteParam) =>
    ["enterprise", "entra-compliance", keyTenant(tenantId)] as const,
  entraCompliancePreview: (
    tenantId: RouteParam,
    deviceId?: string,
    page?: { readonly limit?: number; readonly offset?: number },
  ) =>
    [
      "enterprise",
      "entra-compliance-preview",
      keyTenant(tenantId),
      deviceId ?? "",
      page?.limit ?? "",
      page?.offset ?? "",
    ] as const,
  directorySync: (tenantId: RouteParam) =>
    ["enterprise", "directory-sync", keyTenant(tenantId)] as const,
  googleDirectorySync: (tenantId: RouteParam) =>
    ["enterprise", "google-directory-sync", keyTenant(tenantId)] as const,
  domains: (tenantId: RouteParam) => ["enterprise", "domains", keyTenant(tenantId)] as const,
  autopilot: (tenantId: RouteParam) => ["enterprise", "autopilot", keyTenant(tenantId)] as const,
  autopilotDevices: (tenantId: RouteParam) =>
    ["enterprise", "autopilot-devices", keyTenant(tenantId)] as const,
  autopilotProfiles: (tenantId: RouteParam) =>
    ["enterprise", "autopilot-profiles", keyTenant(tenantId)] as const,
};
