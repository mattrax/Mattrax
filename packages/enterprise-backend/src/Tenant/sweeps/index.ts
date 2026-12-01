import { Effect } from "effect";
import { runInvitationExpirySweep } from "./invitationExpiry.ts";
import { runStaleDeviceSweep } from "./staleDevices.ts";
import { runAuthSessionSweep } from "./authSessions.ts";
import { runRetentionSweep } from "./retention.ts";
import { runScepLifecycleSweep } from "./scepLifecycle.ts";
import { runServerCertificateSweep } from "./serverCertificate.ts";
import { runCredentialIssuanceSweep } from "./credentialIssuance.ts";
import { runCredentialAlertSweep } from "./credentialAlerts.ts";
import { runWebhookSweep } from "./webhooks.ts";
import { runGroupMembershipSweep } from "./groupMembership.ts";
import { runAppleInventorySweep } from "./appleInventory.ts";
import { runVppSyncSweep } from "./vpp.ts";
import { runCommandSweep } from "./commands.ts";
import { runFleetMigrationSweep } from "./fleetMigrations.ts";
import { runArchiveRetentionSweep } from "./archiveRetention.ts";
import { runDashboardReportSweep } from "./dashboardReports.ts";
import { runSoftwareComplianceAlertSweep } from "./softwareCompliance.ts";
import { runEmailOutboxSweep } from "./emailOutbox.ts";
import { runBillingUsageSweep } from "./billing.ts";
import { runTenantJobSweep } from "./tenantJobs.ts";
import type { MaintenanceSweepDefinition } from "./types.ts";

export * from "./shared.ts";
export * from "./invitationExpiry.ts";
export * from "./staleDevices.ts";
export * from "./authSessions.ts";
export * from "./retention.ts";
export * from "./scepLifecycle.ts";
export * from "./serverCertificate.ts";
export * from "./credentialIssuance.ts";
export * from "./credentialAlerts.ts";
export * from "./webhooks.ts";
export * from "./groupMembership.ts";
export * from "./appleInventory.ts";
export * from "./vpp.ts";
export * from "./commands.ts";
export * from "./fleetMigrations.ts";
export * from "./archiveRetention.ts";
export * from "./dashboardReports.ts";
export * from "./softwareCompliance.ts";
export * from "./emailOutbox.ts";
export * from "./billing.ts";

export * from "./tenantJobs.ts";

export * from "./entraConsent.ts";
export * from "./types.ts";

/**
 * The standard daily sweep set, in the order behaviour depends on.
 *
 * Order matters where one sweep repairs state another reads:
 * - stale devices before group membership, so a group sees the new status;
 * - SCEP rotation and the origin probe before credential issuance, so issuance
 *   acts on the repaired state;
 * - issuance before credential alerts, so alerts describe that state;
 * - dashboard reports before the outbox drain that delivers them;
 * - generic command retention before the Windows-specific sweep, so terminal
 *   rows are counted once.
 *
 * A host with fewer dependencies can pass any ordered subset to
 * `runMaintenanceSweeps`.
 */
export const ALL_MAINTENANCE_SWEEPS = Object.freeze([
  { name: "invitations", run: (options) => runInvitationExpirySweep(options) },
  { name: "stale-devices", run: (options) => runStaleDeviceSweep(options) },
  { name: "auth-sessions", run: (options) => runAuthSessionSweep(options) },
  { name: "retention", run: (options) => runRetentionSweep(options) },
  { name: "scep-lifecycle", run: (options) => runScepLifecycleSweep(options) },
  {
    name: "server-certificate",
    run: (options, context) =>
      runServerCertificateSweep(options).pipe(
        Effect.tap((result) =>
          Effect.sync(() => {
            context.serverCertificateState = result.state;
            context.serverCertificateObserved = true;
          }),
        ),
        Effect.map((result) => ({ serverCertificateChecked: result.checked ? 1 : 0 })),
      ),
  },
  {
    name: "credential-issuance",
    run: (options, context) => {
      const state = context.serverCertificateState;
      const domain =
        options.serverCertificateOrigin && state
          ? { origin: options.serverCertificateOrigin, state }
          : context.serverCertificateObserved
            ? null
            : undefined;

      return runCredentialIssuanceSweep(options, domain);
    },
  },
  { name: "credential-alerts", run: (options) => runCredentialAlertSweep(options) },
  { name: "dashboard-reports", run: (options) => runDashboardReportSweep(options) },
  {
    name: "software-licence-alerts",
    run: (options) => runSoftwareComplianceAlertSweep(options),
  },
  { name: "email-outbox", run: (options) => runEmailOutboxSweep(options) },
  { name: "webhooks", run: (options) => runWebhookSweep(options) },
  { name: "group-membership", run: (options) => runGroupMembershipSweep(options) },
  { name: "apple-inventory", run: (options) => runAppleInventorySweep(options) },
  { name: "vpp-sync", run: (options) => runVppSyncSweep(options) },
  { name: "commands", run: (options) => runCommandSweep(options) },
  { name: "fleet-migrations", run: (options) => runFleetMigrationSweep(options) },
  { name: "archive-retention", run: (options) => runArchiveRetentionSweep(options) },
  { name: "billing-usage", run: (options) => runBillingUsageSweep(options) },
  // Last: retries durable tenant jobs (backup/export/restore/cutover) whose
  // background delivery was lost with an isolate. Each job resumes from its
  // committed cursor.
  { name: "tenant-jobs", run: (options) => runTenantJobSweep(options) },
] satisfies ReadonlyArray<MaintenanceSweepDefinition>);
