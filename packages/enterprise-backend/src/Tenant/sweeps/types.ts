import type { Effect } from "effect";
import type { HttpClient } from "effect/http";
import type { Db, R2 } from "@mattrax/enterprise-core";
import type { ServerCertificateInfo } from "@mattrax/enterprise-domain";
import type {
  InvitationExpirySweepOptions,
  InvitationExpirySweepResult,
} from "./invitationExpiry.ts";
import type { StaleDeviceSweepOptions, StaleDeviceSweepResult } from "./staleDevices.ts";
import type { AuthSessionSweepOptions, AuthSessionSweepResult } from "./authSessions.ts";
import type { RetentionSweepOptions, RetentionSweepResult } from "./retention.ts";
import type { ScepLifecycleSweepOptions, ScepLifecycleSweepResult } from "./scepLifecycle.ts";
import type { ServerCertificateSweepOptions } from "./serverCertificate.ts";
import type {
  CredentialIssuanceSweepOptions,
  CredentialIssuanceSweepResult,
} from "./credentialIssuance.ts";
import type {
  CredentialAlertSweepOptions,
  CredentialAlertSweepResult,
} from "./credentialAlerts.ts";
import type { WebhookSweepOptions, WebhookSweepResult } from "./webhooks.ts";
import type { GroupMembershipSweepOptions, GroupMembershipSweepResult } from "./groupMembership.ts";
import type { AppleInventorySweepOptions, AppleInventorySweepResult } from "./appleInventory.ts";
import type { VppSyncSweepOptions, VppSyncSweepResult } from "./vpp.ts";
import type { CommandSweepOptions, CommandSweepResult } from "./commands.ts";
import type { FleetMigrationSweepOptions, FleetMigrationSweepResult } from "./fleetMigrations.ts";
import type {
  ArchiveRetentionSweepOptions,
  ArchiveRetentionSweepResult,
} from "./archiveRetention.ts";
import type {
  DashboardReportSweepOptions,
  DashboardReportSweepResult,
} from "./dashboardReports.ts";
import type {
  SoftwareComplianceAlertSweepOptions,
  SoftwareComplianceAlertSweepResult,
} from "./softwareCompliance.ts";
import type { EmailOutboxSweepOptions, EmailOutboxSweepResult } from "./emailOutbox.ts";
import type { BillingUsageSweepOptions, BillingUsageSweepResult } from "./billing.ts";
import type { TenantJobSweepOptions, TenantJobSweepResult } from "./tenantJobs.ts";
import type { SecurityRetentionSweepOptions, SecurityRetentionSweepResult } from "./security.ts";

/**
 * Every option a deployment can pass to maintenance. This is an intersection
 * of the per-sweep option types, so the public shape stays flat while each
 * sweep only documents the fields it owns.
 */
export type MaintenanceOptions = InvitationExpirySweepOptions &
  StaleDeviceSweepOptions &
  AuthSessionSweepOptions &
  RetentionSweepOptions &
  ScepLifecycleSweepOptions &
  ServerCertificateSweepOptions &
  CredentialIssuanceSweepOptions &
  CredentialAlertSweepOptions &
  WebhookSweepOptions &
  GroupMembershipSweepOptions &
  AppleInventorySweepOptions &
  VppSyncSweepOptions &
  CommandSweepOptions &
  FleetMigrationSweepOptions &
  ArchiveRetentionSweepOptions &
  DashboardReportSweepOptions &
  SoftwareComplianceAlertSweepOptions &
  EmailOutboxSweepOptions &
  BillingUsageSweepOptions &
  TenantJobSweepOptions &
  SecurityRetentionSweepOptions;

/** The orchestrator maps the certificate probe's boolean to this counter. */
type ServerCertificateCheckedResult = {
  readonly serverCertificateChecked: number;
};

/** Every counter the full daily run reports. */
export type MaintenanceResult = InvitationExpirySweepResult &
  StaleDeviceSweepResult &
  AuthSessionSweepResult &
  RetentionSweepResult &
  ScepLifecycleSweepResult &
  ServerCertificateCheckedResult &
  CredentialIssuanceSweepResult &
  CredentialAlertSweepResult &
  WebhookSweepResult &
  GroupMembershipSweepResult &
  AppleInventorySweepResult &
  VppSyncSweepResult &
  CommandSweepResult &
  FleetMigrationSweepResult &
  ArchiveRetentionSweepResult &
  DashboardReportSweepResult &
  SoftwareComplianceAlertSweepResult &
  EmailOutboxSweepResult &
  BillingUsageSweepResult &
  TenantJobSweepResult &
  SecurityRetentionSweepResult;

/** All counters start at zero so a skipped sweep still has a reportable value. */
export const EMPTY_MAINTENANCE_RESULT: MaintenanceResult = Object.freeze({
  expiredInvitations: 0,
  staleDevices: 0,
  expiredAuthSessions: 0,
  purgedAuditEntries: 0,
  purgedAccountAuditEntries: 0,
  purgedLoginAttempts: 0,
  purgedEnrollmentAttempts: 0,
  purgedAndroidPubSubMessages: 0,
  credentialAlerts: 0,
  scepCaRotated: 0,
  scepCaRotationFailed: 0,
  purgedScepCaTrust: 0,
  serverCertificateChecked: 0,
  dynamicGroupsEvaluated: 0,
  directoryGroupsEvaluated: 0,
  purgedWebhookDeliveries: 0,
  webhookRetries: 0,
  webhookRetrySucceeded: 0,
  webhookRetryFailed: 0,
  applicationInventoryRefreshes: 0,
  securityInfoRefreshes: 0,
  localAccountRefreshes: 0,
  localAdminPasswordsRotated: 0,
  expiredCommands: 0,
  purgedCommands: 0,
  failedUninstalls: 0,
  purgedWindowsCommands: 0,
  purgedWindowsFailures: 0,
  purgedApplicationUsageRows: 0,
  scepCasIssued: 0,
  scepCasFailed: 0,
  missingApnsCertificates: 0,
  apnsCsrsGenerated: 0,
  missingDomainCertificates: 0,
  domainCertificateProbeFailed: 0,
  domainCertificateRequests: 0,
  expiredScriptRuns: 0,
  purgedScriptRuns: 0,
  migrationDevicesEnrolled: 0,
  migrationDevicesStuck: 0,
  purgedTenantDeletionLogs: 0,
  purgedHandoverArchives: 0,
  purgedDiagnosticsArchives: 0,
  purgedApprovalRequests: 0,
  billingUsageReported: 0,
  billingUsageFailed: 0,
  emailOutboxSent: 0,
  emailOutboxRetried: 0,
  emailOutboxFailed: 0,
  purgedEmailOutbox: 0,
  reportsQueued: 0,
  reportsSkipped: 0,
  reportsFailed: 0,
  purgedReportRuns: 0,
  softwareLicenceAlerts: 0,
  vppSynced: 0,
  vppFailed: 0,
  tenantJobsClaimed: 0,
  tenantJobsSucceeded: 0,
  tenantJobsFailed: 0,
  tenantJobsRetried: 0,
  tenantJobsRecovered: 0,
  purgedSecurityEvents: 0,
});

/**
 * State one sweep may hand to a later sweep in the same run. The orchestrator
 * owns it; a sweep scheduled on its own does not need it.
 */
export type MaintenanceSweepContext = {
  readonly now: Date;
  /** Latest origin TLS observation, consumed by credential issuance. */
  serverCertificateState: ServerCertificateInfo | null;
  /**
   * True once the server-certificate sweep has resolved an observation, even
   * when that observation is `null`. Credential issuance then skips its own
   * probe so the origin is not checked twice in one run.
   */
  serverCertificateObserved: boolean;
};

/**
 * One schedulable maintenance sweep. The orchestrator only needs this shape, so
 * a deployment can pass the subset its dependencies support. The registry uses
 * the unified options bag to keep the public shape flat; the sweep functions
 * themselves declare the narrower option type each sweep owns.
 */
export type MaintenanceSweepDefinition = {
  readonly name: string;
  readonly run: (
    options: MaintenanceOptions,
    context: MaintenanceSweepContext,
  ) => Effect.Effect<Partial<MaintenanceResult>, unknown, Db | R2 | HttpClient.HttpClient>;
};
