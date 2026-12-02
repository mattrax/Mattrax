import { and, asc, eq, gt, inArray, lt } from "drizzle-orm";
import { Effect } from "effect";
import { Db, pruneWindowsFailures, schema as s } from "@mattrax/enterprise-core";
import { pruneLoginAttempts } from "../../Account/loginAttempts.ts";
import { applicationUsageRetentionCutoff } from "@mattrax/enterprise-domain";
import { DAY_MS, deleteExpiredInBatches } from "./shared.ts";

export type RetentionSweepOptions = {
  /** Injectable clock for tests. Defaults to `new Date()`. */
  readonly now?: Date;
  /**
   * Audit entries older than this many days are deleted. Defaults to 365.
   * Set to `0` to disable audit retention (entries are kept indefinitely).
   */
  readonly auditRetentionDays?: number;
  /**
   * Terminal approval requests and their decisions older than this many days
   * are deleted. Defaults to 90; pending requests are never pruned. Set to
   * `0` to keep approval history indefinitely.
   */
  readonly approvalRetentionDays?: number;
  /**
   * Enrollment-attempt diagnostics older than this many days are deleted.
   * Defaults to 30. Set to `0` to keep them indefinitely.
   */
  readonly enrollmentAttemptRetentionDays?: number;
  /**
   * Android Pub/Sub idempotency records older than this many days are deleted.
   * Defaults to 30. Set to `0` to keep them indefinitely.
   */
  readonly androidPubSubRetentionDays?: number;
  /**
   * Windows enrollment and management failure history older than this many
   * days is deleted. Defaults to 30 so the diagnostics that explain a failed
   * enrollment outlive a device's first few support cycles but do not grow
   * forever. Set to `0` to keep it indefinitely.
   */
  readonly windowsFailureRetentionDays?: number;
};

export type RetentionSweepResult = {
  readonly purgedAuditEntries: number;
  /** Account-scoped audit rows deleted by the same retention window. */
  readonly purgedAccountAuditEntries: number;
  /** Sign-in attempt rows deleted by the same retention window. */
  readonly purgedLoginAttempts: number;
  /** Enrollment-attempt diagnostics deleted this run. */
  readonly purgedEnrollmentAttempts: number;
  /** Android Pub/Sub idempotency records deleted this run. */
  readonly purgedAndroidPubSubMessages: number;
  /** Windows enrollment/management failure records deleted by retention. */
  readonly purgedWindowsFailures: number;
  /** Per-application usage rows deleted by their tenant's retention window. */
  readonly purgedApplicationUsageRows: number;
  /** Terminal approval requests (and their decisions) deleted by retention. */
  readonly purgedApprovalRequests: number;
};

/**
 * Bounded database retention for audit history, approvals, realtime events and
 * short-lived diagnostic ledgers.
 *
 * Every window is independent: set it to `0` to keep that history
 * indefinitely. The ephemeral realtime stream always keeps one day, because it
 * only bridges a browser connection or a bounded reconnect.
 */
export const runRetentionSweep = (
  options: RetentionSweepOptions = {},
): Effect.Effect<RetentionSweepResult, unknown, Db> =>
  Effect.gen(function* () {
    const db = yield* Db;
    const now = options.now ?? new Date();
    const auditRetentionDays = options.auditRetentionDays ?? 365;
    const approvalRetentionDays = options.approvalRetentionDays ?? 90;
    const enrollmentAttemptRetentionDays = options.enrollmentAttemptRetentionDays ?? 30;
    const androidPubSubRetentionDays = options.androidPubSubRetentionDays ?? 30;
    // Watch profile consumption rows only need to outlive their token. They
    // are keyed by (device, token hash), so pruning expired rows never revives
    // a hash that is still inside its pairing window.
    yield* db.delete(s.appleWatchProfileUse).where(lt(s.appleWatchProfileUse.expiresAt, now));

    const result = {
      purgedAuditEntries: 0,
      purgedAccountAuditEntries: 0,
      purgedLoginAttempts: 0,
      purgedEnrollmentAttempts: 0,
      purgedAndroidPubSubMessages: 0,
      purgedWindowsFailures: 0,
      purgedApprovalRequests: 0,
      purgedApplicationUsageRows: 0,
    };

    // Audit retention. Opt out with `auditRetentionDays: 0`.
    if (auditRetentionDays > 0) {
      const auditCutoff = new Date(now.getTime() - auditRetentionDays * DAY_MS);

      result.purgedAuditEntries = yield* deleteExpiredInBatches(
        db,
        s.auditLog,
        lt(s.auditLog.createdAt, auditCutoff),
      );

      // The account stream uses the same retention setting: one privacy policy
      // covers every audit record the deployment keeps.
      result.purgedAccountAuditEntries = yield* deleteExpiredInBatches(
        db,
        s.accountAuditLog,
        lt(s.accountAuditLog.createdAt, auditCutoff),
      );

      // The login log is the same kind of account history and follows the same
      // window, so an account holder and an operator see one privacy policy.
      result.purgedLoginAttempts = yield* pruneLoginAttempts(db, auditCutoff);
    }

    // Realtime notifications only bridge a browser connection or a bounded
    // reconnect. A day is far longer than any client cursor, so keeping them
    // beyond it has no value and would make the stream table grow with fleet
    // check-in traffic. This is independent of audit retention.
    yield* deleteExpiredInBatches(
      db,
      s.realtimeEvent,
      lt(s.realtimeEvent.createdAt, new Date(now.getTime() - DAY_MS)),
    );

    // Approval history is security evidence, not live state. Terminal requests
    // older than the retention window are deleted; MySQL cascades their
    // decisions. Pending requests are never pruned here.
    if (approvalRetentionDays > 0) {
      const approvalCutoff = new Date(now.getTime() - approvalRetentionDays * DAY_MS);

      result.purgedApprovalRequests = yield* deleteExpiredInBatches(
        db,
        s.approvalRequest,
        and(
          inArray(s.approvalRequest.status, ["approved", "rejected", "expired", "cancelled"]),
          lt(s.approvalRequest.updatedAt, approvalCutoff),
        )!,
      );
    }

    // Enrollment-attempt diagnostics are only useful for a short window.
    if (enrollmentAttemptRetentionDays > 0) {
      const attemptCutoff = new Date(now.getTime() - enrollmentAttemptRetentionDays * DAY_MS);

      result.purgedEnrollmentAttempts = yield* deleteExpiredInBatches(
        db,
        s.enrollmentAttempt,
        lt(s.enrollmentAttempt.createdAt, attemptCutoff),
      );
    }

    // Android Pub/Sub deliveries are deduped by message id; the ledger only
    // needs to outlive Pub/Sub's redelivery window.
    if (androidPubSubRetentionDays > 0) {
      const androidCutoff = new Date(now.getTime() - androidPubSubRetentionDays * DAY_MS);

      result.purgedAndroidPubSubMessages = yield* deleteExpiredInBatches(
        db,
        s.androidPubSubMessage,
        lt(s.androidPubSubMessage.receivedAt, androidCutoff),
      );
    }

    // Windows enrollment/management failure history is diagnostic, not an
    // audit log: keep it for the same month as enrollment attempts. A device
    // that never enrolled has no other durable trace of why.
    result.purgedWindowsFailures = yield* pruneWindowsFailures(db, {
      now,
      retentionDays: options.windowsFailureRetentionDays,
    });

    // Application usage has a per-tenant window because it is endpoint
    // telemetry, not deployment audit history. A tenant that disabled the
    // feature keeps only rows from before that choice until they expire.
    // Page by organization id. An unordered LIMIT 5000 would silently stop
    // enforcing retention for every tenant after the first page.
    let cursor: string | undefined;

    while (true) {
      const page = yield* db
        .select({
          id: s.organization.id,
          retentionDays: s.organization.applicationUsageRetentionDays,
        })
        .from(s.organization)
        .where(cursor ? gt(s.organization.id, cursor) : undefined)
        .orderBy(asc(s.organization.id))
        .limit(1_000);

      if (page.length === 0) break;

      for (const tenant of page) {
        const cutoff = applicationUsageRetentionCutoff(now, tenant.retentionDays);

        if (!cutoff) continue;

        result.purgedApplicationUsageRows += yield* deleteExpiredInBatches(
          db,
          s.applicationUsageDaily,
          and(
            eq(s.applicationUsageDaily.organizationId, tenant.id),
            lt(s.applicationUsageDaily.day, cutoff),
          )!,
        );
      }

      cursor = page.at(-1)!.id;
    }

    return result;
  });
