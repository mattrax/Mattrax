import { Effect, Schema } from "effect";
import { and, desc, eq, gte, inArray } from "drizzle-orm";
import type { HttpClient } from "effect/http";
import { Db, schema as s } from "@mattrax/enterprise-core";
import { writeSystemAudit } from "@mattrax/mdm-core";

const QUEUED_ACTION = "sso.consent_revocation_queued";
const TERMINAL_ACTIONS = [
  "sso.consent_revoked",
  "sso.consent_revocation_skipped",
  "sso.consent_revocation_failed",
] as const;

const DAY_MS = 24 * 60 * 60 * 1_000;

export type EntraConsentRevocationOutcome = {
  readonly status: "revoked" | "skipped" | "failed";
  readonly grantsRemoved?: number;
  readonly reason?: string;
};

export type EntraConsentCleanupSweepOptions = {
  /**
   * Provider call. The sweep supplies the tenant and whether the link was
   * verified; the host builds the Graph client it has credentials for. Omit it
   * when Graph is unconfigured: queued rows are then resolved as skipped.
   */
  readonly revokeEntraConsent?: (input: {
    readonly organizationId: string;
    readonly azureTenantId: string;
    readonly linkVerified: boolean;
  }) => Effect.Effect<EntraConsentRevocationOutcome, unknown, HttpClient.HttpClient>;
  /** Queued entries older than this are ignored. Defaults to 7 days. */
  readonly windowDays?: number;
  /** Maximum queued entries examined per run. Defaults to 100. */
  readonly limit?: number;
};

export type EntraConsentCleanupSweepResult = {
  /** Stuck queued entries found without a terminal audit row. */
  readonly entraConsentPending: number;
  /** Cleanup attempts that wrote a terminal audit row. */
  readonly entraConsentCompleted: number;
  /** Attempts whose provider call failed and recorded a terminal failure. */
  readonly entraConsentFailed: number;
};

const empty = (): EntraConsentCleanupSweepResult => ({
  entraConsentPending: 0,
  entraConsentCompleted: 0,
  entraConsentFailed: 0,
});

const jsonObject = (value: unknown) =>
  Schema.is(Schema.Record(Schema.String, Schema.Json))(value) ? value : null;

const tenantIdOf = (metadata: unknown) => {
  const object = jsonObject(metadata);
  const value = object?.["azureTenantId"];

  return Schema.is(Schema.String)(value) && value.length > 0 ? value : null;
};

/**
 * Retry Entra consent revocations whose queued audit row never reached a
 * terminal row.
 *
 * The request path writes `sso.consent_revocation_queued` before handing the
 * Graph call to the host queue. That row is the durable journal: if the isolate
 * freezes, the process dies or the queue drops the job, the next maintenance
 * run finds the queued entry without `sso.consent_revoked`,
 * `sso.consent_revocation_failed` or `sso.consent_revocation_skipped` and
 * retries it. The sweep is bounded and idempotent; a successful retry writes
 * the terminal row so it is not attempted again.
 */
export const runEntraConsentCleanupSweep = (
  options: EntraConsentCleanupSweepOptions = {},
  now: Date = new Date(),
): Effect.Effect<EntraConsentCleanupSweepResult, unknown, Db | HttpClient.HttpClient> =>
  Effect.gen(function* () {
    const db = yield* Db;
    const result = { ...empty() };
    const windowDays = options.windowDays ?? 7;
    const limit = Math.min(Math.max(options.limit ?? 100, 1), 500);
    const cutoff = new Date(now.getTime() - windowDays * DAY_MS);

    // Newest first: the budget must cover recent actionable entries even when
    // many older rows already have a terminal audit row. The action-leading
    // index keeps this from scanning the whole seven-day window.
    const queued = yield* db
      .select({
        organizationId: s.auditLog.organizationId,
        metadata: s.auditLog.metadata,
        createdAt: s.auditLog.createdAt,
      })
      .from(s.auditLog)
      .where(and(eq(s.auditLog.action, QUEUED_ACTION), gte(s.auditLog.createdAt, cutoff)))
      .orderBy(desc(s.auditLog.createdAt))
      .limit(limit);

    if (queued.length === 0) return result;

    // A key can have several queued rows (unlink, re-link, unlink again).
    // Retain the newest queued time; a terminal row only completes the queue
    // entries that preceded it.
    const pending = new Map<
      string,
      { organizationId: string; azureTenantId: string; queuedAt: number }
    >();

    for (const row of queued) {
      const azureTenantId = tenantIdOf(row.metadata);

      if (!azureTenantId) continue;

      const key = `${row.organizationId}:${azureTenantId}`;
      const queuedAt = row.createdAt.getTime();
      const previous = pending.get(key);

      if (!previous || queuedAt > previous.queuedAt)
        pending.set(key, { organizationId: row.organizationId, azureTenantId, queuedAt });
    }

    if (pending.size === 0) return result;

    const organizationIds = [...new Set([...pending.values()].map((row) => row.organizationId))];

    const terminal = yield* db
      .select({
        organizationId: s.auditLog.organizationId,
        metadata: s.auditLog.metadata,
        createdAt: s.auditLog.createdAt,
      })
      .from(s.auditLog)
      .where(
        and(
          inArray(s.auditLog.organizationId, organizationIds),
          inArray(s.auditLog.action, [...TERMINAL_ACTIONS]),
          gte(s.auditLog.createdAt, cutoff),
        ),
      )
      .orderBy(desc(s.auditLog.createdAt))
      .limit(limit * 5);

    // Latest terminal time per key. A terminal row from an earlier unlink must
    // not mark a newer queued entry complete: the re-link may have queued a new
    // revocation after that terminal row was written.
    const completed = new Map<string, number>();

    for (const row of terminal) {
      const azureTenantId = tenantIdOf(row.metadata);

      if (!azureTenantId) continue;

      const key = `${row.organizationId}:${azureTenantId}`;
      const terminalAt = row.createdAt.getTime();
      const previous = completed.get(key);

      if (previous === undefined || terminalAt > previous) completed.set(key, terminalAt);
    }

    result.entraConsentPending = [...pending.entries()].filter(([key, entry]) => {
      const terminalAt = completed.get(key);

      return terminalAt === undefined || terminalAt < entry.queuedAt;
    }).length;

    const record = (organizationId: string, action: string, metadata: Schema.Json) =>
      writeSystemAudit(db, {
        organizationId,
        action,
        targetType: "sso",
        targetId: organizationId,
        metadata,
      }).pipe(
        Effect.catchCause((cause) =>
          Effect.logWarning(
            `Entra consent cleanup audit write failed for ${organizationId}: ${String(cause)}`,
          ),
        ),
      );

    // Two hosts may run this sweep at once. Both can retry the same queued row
    // and write duplicate terminal audit rows; that is harmless (the journal
    // only needs one terminal row newer than the queue entry) and avoids a
    // cross-instance lock for a rarely exercised recovery path.
    for (const [key, entry] of pending) {
      const terminalAt = completed.get(key);

      if (terminalAt !== undefined && terminalAt >= entry.queuedAt) continue;

      const linkVerified = yield* entraLinkWasVerified(db, entry.organizationId);

      const outcome = options.revokeEntraConsent
        ? yield* options
            .revokeEntraConsent({
              organizationId: entry.organizationId,
              azureTenantId: entry.azureTenantId,
              linkVerified,
            })
            .pipe(
              Effect.catchCause((cause) =>
                Effect.succeed({
                  status: "failed" as const,
                  reason: String(cause).slice(0, 200),
                  grantsRemoved: 0,
                }),
              ),
            )
        : {
            status: "skipped" as const,
            reason: "Microsoft Graph credentials are not configured.",
          };

      if (outcome.status === "revoked") {
        yield* record(entry.organizationId, "sso.consent_revoked", {
          azureTenantId: entry.azureTenantId,
          result: "revoked",
          grantsRemoved: outcome.grantsRemoved ?? 0,
        });
        result.entraConsentCompleted += 1;

        continue;
      }

      if (outcome.status === "skipped") {
        yield* record(entry.organizationId, "sso.consent_revocation_skipped", {
          azureTenantId: entry.azureTenantId,
          result: "skipped",
          reason: outcome.reason ?? "Microsoft Graph credentials are not configured.",
        });
        result.entraConsentCompleted += 1;

        continue;
      }

      // A failed outcome is terminal by design: one transient Graph error ends
      // this cleanup attempt, and the operator retries by unlinking again.
      yield* record(entry.organizationId, "sso.consent_revocation_failed", {
        azureTenantId: entry.azureTenantId,
        result: "failed",
        message: outcome.reason ?? "Microsoft Graph rejected the request.",
        httpStatus: null,
        grantsRemoved: outcome.grantsRemoved ?? 0,
      });
      result.entraConsentFailed += 1;
    }

    return result;
  });

const entraLinkWasVerified = (
  db: Db["Service"],
  organizationId: string,
): Effect.Effect<boolean, unknown> =>
  Effect.gen(function* () {
    const sync = yield* db.query.entraDirectorySync.findFirst({ where: { organizationId } });

    if (sync?.lastSyncedAt != null || sync?.domainsSyncedAt != null) return true;

    const identity = yield* db.query.ssoIdentity.findFirst({ where: { organizationId } });

    if (identity) return true;

    const directoryUser = yield* db.query.user.findFirst({
      where: { organizationId, source: "entra" },
    });

    return directoryUser !== undefined;
  });
