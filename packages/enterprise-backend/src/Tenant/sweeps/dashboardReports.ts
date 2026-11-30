import { Effect } from "effect";
import { Db } from "@mattrax/enterprise-core";
import { purgeDashboardReportRuns, runScheduledReports } from "../../Dashboard/reportRun.ts";
import type { EmailAddress, EmailTransport } from "@mattrax/email";

export type DashboardReportSweepOptions = {
  /** Injectable clock for tests. Defaults to `new Date()`. */
  readonly now?: Date;
  /**
   * Generate and queue due dashboard reports. Defaults to true. Reports are
   * queued through the outbox and drained by the same run, so this has no
   * effect without an email transport.
   */
  readonly reports?: boolean;
  /** Transport for the transactional-email outbox. */
  readonly email?: EmailTransport | null;
  /** Envelope sender for report mail; defaults to the built-in sender. */
  readonly reportEmailFrom?: EmailAddress;
};

export type DashboardReportSweepResult = {
  /** Scheduled dashboard reports generated and queued this run. */
  readonly reportsQueued: number;
  /** Reports already queued for their period, or whose attempt cap is reached. */
  readonly reportsSkipped: number;
  /** Reports whose render or queue step failed (retried next run). */
  readonly reportsFailed: number;
  /** Report run history rows deleted by retention. */
  readonly purgedReportRuns: number;
};

/**
 * Scheduled dashboard reports. Each report is a dashboard snapshot rendered to
 * CSV/PDF and queued for its recipients. Claiming a `(report, period)` row
 * makes this safe to run from the hourly and daily triggers; the outbox drain
 * delivers what this sweep queued.
 *
 * Old attempts are pruned even when no mailer is configured: history written
 * before a transport was removed would otherwise never expire.
 */
export const runDashboardReportSweep = (
  options: DashboardReportSweepOptions = {},
): Effect.Effect<DashboardReportSweepResult, unknown, Db> =>
  Effect.gen(function* () {
    const db = yield* Db;
    const now = options.now ?? new Date();
    const result = {
      reportsQueued: 0,
      reportsSkipped: 0,
      reportsFailed: 0,
      purgedReportRuns: 0,
    };

    if (options.reports === false) return result;

    if (options.email) {
      const reports = yield* runScheduledReports({
        db,
        email: options.email,
        from: options.reportEmailFrom,
        now,
      });

      result.reportsQueued = reports.queued;
      result.reportsSkipped = reports.skipped;
      result.reportsFailed = reports.failed;
    }

    result.purgedReportRuns = yield* purgeDashboardReportRuns(db, now);

    return result;
  });
