import { Cause, Effect } from "effect";
import type { HttpClient } from "effect/http";
import type { Db, R2 } from "@mattrax/enterprise-core";
import { runInvitationExpirySweep } from "./sweeps/invitationExpiry.ts";
import { runStaleDeviceSweep } from "./sweeps/staleDevices.ts";
import { runAuthSessionSweep } from "./sweeps/authSessions.ts";
import { runRetentionSweep } from "./sweeps/retention.ts";
import { runScepLifecycleSweep } from "./sweeps/scepLifecycle.ts";
import { runServerCertificateSweep } from "./sweeps/serverCertificate.ts";
import { runCredentialIssuanceSweep } from "./sweeps/credentialIssuance.ts";
import { runCredentialAlertSweep } from "./sweeps/credentialAlerts.ts";
import { runWebhookSweep } from "./sweeps/webhooks.ts";
import { runGroupMembershipSweep } from "./sweeps/groupMembership.ts";
import { runAppleInventorySweep } from "./sweeps/appleInventory.ts";
import { runVppSyncSweep } from "./sweeps/vpp.ts";
import { runCommandSweep } from "./sweeps/commands.ts";
import { runFleetMigrationSweep } from "./sweeps/fleetMigrations.ts";
import { runArchiveRetentionSweep } from "./sweeps/archiveRetention.ts";
import { runDashboardReportSweep } from "./sweeps/dashboardReports.ts";
import { runEmailOutboxSweep } from "./sweeps/emailOutbox.ts";
import { runBillingUsageSweep } from "./sweeps/billing.ts";
import { runTenantJobSweep } from "./sweeps/tenantJobs.ts";
import { runSecurityRetentionSweep } from "./sweeps/security.ts";
import { runSoftwareComplianceAlertSweep } from "./sweeps/softwareCompliance.ts";
import { EMPTY_MAINTENANCE_RESULT } from "./sweeps/types.ts";
import type {
  MaintenanceOptions,
  MaintenanceResult,
  MaintenanceSweepContext,
  MaintenanceSweepDefinition,
} from "./sweeps/types.ts";

type MutableMaintenanceResult = {
  -readonly [Key in keyof MaintenanceResult]: MaintenanceResult[Key];
};

export type MaintenanceRunConfig = {
  /**
   * Ordered sweep subset to run. Defaults to the standard daily set. Pass only
   * the sweeps a deployment's dependencies support; each sweep is also exported
   * individually for its own schedule.
   */
  readonly sweeps?: ReadonlyArray<MaintenanceSweepDefinition>;
};

/**
 * Compose maintenance sweeps and merge their counters.
 *
 * The orchestrator deliberately owns no sweep logic: it fixes one clock and one
 * shared context for the run, executes the supplied sweeps in order and folds
 * each result over the zero-filled `MaintenanceResult`.
 *
 * A sweep that fails is logged and contributes no counters, so the remaining
 * sweeps still run: this is the only place several of them run (retention,
 * outbox delivery, billing usage and so on), every sweep is idempotent, and the
 * next run retries the failed one. A cancelled run still propagates
 * interruption.
 */
export const runMaintenanceSweeps = (
  sweeps: ReadonlyArray<MaintenanceSweepDefinition>,
  options: MaintenanceOptions = {},
): Effect.Effect<MaintenanceResult, unknown, Db | R2 | HttpClient.HttpClient> =>
  Effect.gen(function* () {
    // One clock for the whole run: a date-bucket sweep and the retention
    // sweeps must agree on "now" even if the run crosses midnight.
    const now = options.now ?? new Date();
    const context: MaintenanceSweepContext = {
      now,
      serverCertificateState: null,
      serverCertificateObserved: false,
    };
    // One mutable accumulator; readonly is a public contract, not an internal
    // one, and Object.assign avoids re-creating the 55-counter object per sweep.
    const result: MutableMaintenanceResult = { ...EMPTY_MAINTENANCE_RESULT };

    for (const sweep of sweeps) {
      const part = yield* sweep.run({ ...options, now }, context).pipe(
        // A stable span name per sweep keeps the aggregate daily span
        // readable without leaking tenant data into a metric label.
        Effect.withSpan(`maintenance.${sweep.name}`),
        // One failing sweep must not skip every later one. Each counter is
        // reported as zero for this run and the sweep is retried next time;
        // interruption (a cancelled run) still propagates.
        Effect.catchCauseIf(
          (cause) => !Cause.hasInterrupts(cause),
          (cause) =>
            Effect.gen(function* () {
              yield* Effect.logWarning(`Maintenance sweep ${sweep.name} failed: ${String(cause)}`);

              return {} satisfies Partial<MaintenanceResult>;
            }),
        ),
      );

      Object.assign(result, part);
    }

    return result;
  });

/**
 * Idempotent scheduled maintenance shared by the Cloud Worker cron trigger and
 * any other host that owns an Enterprise database (for example a self-hosted
 * mttx deployment with the Enterprise schema).
 *
 * Every step is safe to run repeatedly: expired invitations only move from
 * `pending` to `expired`, stale devices only move from `enrolled` to
 * `unenrolled`, and the deletion cutoffs use the provided clock.
 *
 * This is the convenience wrapper over `runMaintenanceSweeps` with the full
 * standard sweep set. A deployment that only has some dependencies can call
 * the individual sweep functions directly, or pass a subset to
 * `runMaintenanceSweeps`.
 */
export const runMaintenance = (
  options: MaintenanceOptions = {},
  config: MaintenanceRunConfig = {},
): Effect.Effect<MaintenanceResult, unknown, Db | R2 | HttpClient.HttpClient> =>
  runMaintenanceSweeps(config.sweeps ?? ALL_MAINTENANCE_SWEEPS, options);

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
  { name: "software-licence-alerts", run: (options) => runSoftwareComplianceAlertSweep(options) },
  { name: "email-outbox", run: (options) => runEmailOutboxSweep(options) },
  { name: "webhooks", run: (options) => runWebhookSweep(options) },
  { name: "group-membership", run: (options) => runGroupMembershipSweep(options) },
  { name: "apple-inventory", run: (options) => runAppleInventorySweep(options) },
  { name: "vpp-sync", run: (options) => runVppSyncSweep(options) },
  { name: "commands", run: (options) => runCommandSweep(options) },
  { name: "fleet-migrations", run: (options) => runFleetMigrationSweep(options) },
  { name: "archive-retention", run: (options) => runArchiveRetentionSweep(options) },
  { name: "security-retention", run: (options) => runSecurityRetentionSweep(options) },
  { name: "billing-usage", run: (options) => runBillingUsageSweep(options) },
  // Last: retries durable tenant jobs (backup/export/restore/cutover) whose
  // background delivery was lost with an isolate. Each job resumes from its
  // committed cursor.
  { name: "tenant-jobs", run: (options) => runTenantJobSweep(options) },
] satisfies ReadonlyArray<MaintenanceSweepDefinition>);
