import { AuditId, JobId } from "@mattrax/crypto";
import { Cause, Data, Effect, Fiber, Schema } from "effect";
import { and, asc, desc, eq, inArray, lt, lte } from "drizzle-orm";
import type { R2 } from "@mattrax/enterprise-core";
import { schema } from "@mattrax/enterprise-core";
import type {
  TenantJobCursor,
  TenantJobInfo,
  TenantJobKind,
  TenantJobProgress,
  TenantJobStatus,
} from "@mattrax/enterprise-domain";
import { TENANT_JOB_KINDS, TENANT_JOB_TERMINAL_STATUSES } from "@mattrax/enterprise-domain";
import type { EnterpriseDb } from "../schema.ts";

/** A row claimed by a background worker. */
export type TenantJobRow = typeof schema.tenantJob.$inferSelect;

/** A database handle that can write job state (a pool or one transaction). */
export type TenantJobDb = Pick<EnterpriseDb, "select" | "insert" | "update" | "delete">;

/** The worker that owns a claim. */
export type TenantJobClaim = Pick<TenantJobRow, "id" | "claims">;

/**
 * The worker no longer owns the row: the sweep requeued it or another worker
 * claimed it. The runner stops without failing or completing the job.
 */
export class TenantJobClaimLost extends Data.TaggedError("TenantJobClaimLost")<
  Record<never, never>
> {}

/** Another non-terminal mutating transfer already owns this tenant. */
export class TenantJobConflict extends Data.TaggedError("TenantJobConflict")<{
  readonly message: string;
}> {}

/**
 * Refuse a mutating transfer while a restore or cutover import is queued or
 * running. Both execute the same `reset` phase, so letting them overlap would
 * delete rows the other is inserting. A cutover export is read-only and does
 * not participate.
 *
 * This is a best-effort check, not a database constraint: two simultaneous
 * requests can both read an empty set before either inserts. The second write
 * still cannot interleave a running restore because the claim fence owns the
 * row; the residual race is between two requests that have not claimed yet.
 */
export const assertNoActiveTenantTransfer = (
  db: TenantJobDb,
  organizationId: string,
): Effect.Effect<void, TenantJobConflict | unknown> =>
  Effect.gen(function* () {
    const rows = yield* db
      .select({ id: schema.tenantJob.id, kind: schema.tenantJob.kind, input: schema.tenantJob.input })
      .from(schema.tenantJob)
      .where(
        and(
          eq(schema.tenantJob.organizationId, organizationId),
          inArray(schema.tenantJob.kind, ["restore", "cutover"]),
          inArray(schema.tenantJob.status, ["queued", "running"]),
        ),
      );

    const mutating = rows.some((row) => {
      if (row.kind === "restore") return true;

      const input = (row.input ?? {}) as { readonly action?: unknown };

      return row.kind === "cutover" && input.action === "import";
    });

    if (mutating)
      return yield* Effect.fail(
        new TenantJobConflict({
          message:
            "A restore or cutover import is already running for this tenant. Wait for it to finish or fail before starting another.",
        }),
      );
  });

/** Failed attempts (not claims) before a job is terminally failed. */
export const TENANT_JOB_MAX_ATTEMPTS = 5;

/**
 * A job interrupted before it can fail is requeued on every stale sweep. Stop
 * after this many claims so a permanently crashing job cannot block the tenant
 * behind the active-transfer guard forever.
 */
export const TENANT_JOB_MAX_CLAIMS = 50;

/** First retry delay; doubled per attempt and capped at one hour. */
export const TENANT_JOB_RETRY_BASE_MS = 30_000;

/** A heartbeat older than this means the isolate died mid-step. */
export const TENANT_JOB_STALE_AFTER_MS = 20 * 60 * 1000;

/** Jobs one sweep tick will claim. */
export const TENANT_JOB_SWEEP_BATCH = 25;

/** Caps how much of a failure can reach the database/UI. */
export const TENANT_JOB_ERROR_MAX_LENGTH = 500;

const retryDelayMs = (attempts: number): number =>
  Math.min(TENANT_JOB_RETRY_BASE_MS * 2 ** Math.max(0, attempts - 1), 60 * 60 * 1000);

/**
 * Redact the obvious secrets before a failure is persisted. Mirrors the backup
 * error path: no emails and no long opaque tokens, truncated to fit the row.
 */
export const describeJobError = (cause: unknown): string => {
  const error = cause instanceof Error ? cause : undefined;
  const text = error ? `${error.name}: ${error.message}` : String(cause);

  return text
    .replaceAll(/[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,}/g, "[email]")
    .replaceAll(/\b[A-Za-z0-9+/=_-]{32,}\b/g, "[redacted]")
    .slice(0, TENANT_JOB_ERROR_MAX_LENGTH);
};

const iso = (value: Date | null | undefined) => (value ? value.toISOString() : null);

export const tenantJobInfo = (row: TenantJobRow): TenantJobInfo => ({
  id: row.id as TenantJobInfo["id"],
  tenantId: row.organizationId as TenantJobInfo["tenantId"],
  kind: row.kind as TenantJobKind,
  status: row.status as TenantJobStatus,
  attempts: row.attempts,
  progress: (row.progress as TenantJobProgress | null) ?? null,
  lastError: row.lastError ?? null,
  hasArtifact: row.artifactKey !== null,
  result: row.result ?? null,
  requestedByAccountId: row.requestedByAccountId ?? null,
  createdAt: row.createdAt.toISOString(),
  startedAt: iso(row.startedAt),
  completedAt: iso(row.completedAt),
  updatedAt: row.updatedAt.toISOString(),
});

export type EnqueueTenantJobInput = {
  /** Pre-generated id, so a caller can stage its input before queueing. */
  readonly id?: string;
  readonly organizationId: string;
  readonly kind: TenantJobKind;
  /** Kind-specific parameters. Never store plaintext secrets here. */
  readonly input?: Record<string, Schema.Json> | null;
  readonly requestedByAccountId?: string | null;
  readonly subjectId?: string | null;
  /** Offset for a retryable job; defaults to the current time. */
  readonly now?: Date;
};

/** Insert a queued job and return its row. The row is the durable queue entry. */
export const enqueueTenantJob = (
  db: TenantJobDb,
  input: EnqueueTenantJobInput,
): Effect.Effect<TenantJobRow, unknown> =>
  Effect.gen(function* () {
    const now = input.now ?? new Date();
    const id = input.id ?? JobId.make();

    yield* db.insert(schema.tenantJob).values({
      id,
      organizationId: input.organizationId,
      kind: input.kind,
      status: "queued",
      attempts: 0,
      input: input.input ?? null,
      cursor: null,
      progress: null,
      result: null,
      lastError: null,
      nextAttemptAt: now,
      requestedByAccountId: input.requestedByAccountId ?? null,
      artifactKey: null,
      subjectId: input.subjectId ?? null,
      createdAt: now,
      startedAt: null,
      completedAt: null,
      updatedAt: now,
    });

    const [row] = yield* db
      .select()
      .from(schema.tenantJob)
      .where(eq(schema.tenantJob.id, id))
      .limit(1);

    if (!row) throw new Error("The queued job could not be read back");
    return row;
  });

export const findTenantJob = (
  db: EnterpriseDb,
  organizationId: string,
  id: string,
): Effect.Effect<TenantJobRow | undefined, unknown> =>
  Effect.gen(function* () {
    const rows = yield* db
      .select()
      .from(schema.tenantJob)
      .where(
        and(eq(schema.tenantJob.id, id), eq(schema.tenantJob.organizationId, organizationId)),
      )
      .limit(1);

    return rows[0];
  });

export const listTenantJobs = (
  db: EnterpriseDb,
  organizationId: string,
  options: { readonly kind?: TenantJobKind; readonly limit?: number } = {},
): Effect.Effect<ReadonlyArray<TenantJobRow>, unknown> =>
  db
    .select()
    .from(schema.tenantJob)
    .where(
      options.kind
        ? and(
            eq(schema.tenantJob.organizationId, organizationId),
            eq(schema.tenantJob.kind, options.kind),
          )
        : eq(schema.tenantJob.organizationId, organizationId),
    )
    .orderBy(desc(schema.tenantJob.createdAt))
    .limit(Math.max(1, Math.min(options.limit ?? 20, 100)));

export type JobAuditActor = {
  readonly accountId: string | null;
  readonly email: string | null;
};

const recordAudit = (
  db: TenantJobDb,
  job: TenantJobRow,
  action: string,
  metadata: Record<string, Schema.Json>,
): Effect.Effect<void, never> =>
  Effect.gen(function* () {
    const accounts = job.requestedByAccountId
      ? yield* db
          .select({ email: schema.account.email })
          .from(schema.account)
          .where(eq(schema.account.id, job.requestedByAccountId))
          .limit(1)
      : [];

    yield* db.insert(schema.auditLog).values({
      id: AuditId.make(),
      organizationId: job.organizationId,
      actorAccountId: job.requestedByAccountId,
      actorEmail: accounts[0]?.email ?? null,
      actorType: job.requestedByAccountId ? "account" : "system",
      category: job.requestedByAccountId ? "account" : "system",
      action,
      targetType: "organization",
      targetId: job.organizationId,
      metadata: { jobId: job.id, kind: job.kind, attempt: job.attempts, ...metadata },
      createdAt: new Date(),
    });
  }).pipe(
    Effect.catch((error) =>
      Effect.logError("Tenant job audit write failed", {
        jobId: job.id,
        organizationId: job.organizationId,
        error,
      }),
    ),
    Effect.asVoid,
  );

/** Audit action prefix for a kind; cutover has separate export/import names. */
const auditAction = (
  job: TenantJobRow,
  phase: "started" | "succeeded" | "failed",
): string => {
  const input = (job.input ?? {}) as { readonly action?: unknown };
  const suffix = phase === "started" ? "started" : phase === "succeeded" ? "succeeded" : "failed";

  if (job.kind === "backup") return `backup.${suffix}`;
  if (job.kind === "export") return `tenant.export_${suffix}`;
  // The restore runner writes the detailed `tenant.restored` entry; the generic
  // lifecycle entry stays distinct so it is not recorded twice.
  if (job.kind === "restore") return `tenant.restore_${suffix}`;

  return input.action === "export"
    ? `tenant.cutover_export_${suffix}`
    : `tenant.cutover_import_${suffix}`;
};

/**
 * Atomically move a due queued row to `running` and increment its attempt
 * counter. Two sweeps racing on the same row: the conditional update lets only
 * one win.
 */
export const claimTenantJob = (
  db: EnterpriseDb,
  id: string,
  now: Date,
): Effect.Effect<TenantJobRow | null, unknown> =>
  Effect.gen(function* () {
    const [current] = yield* db
      .select()
      .from(schema.tenantJob)
      .where(eq(schema.tenantJob.id, id))
      .limit(1);

    if (!current || TENANT_JOB_TERMINAL_STATUSES.has(current.status as TenantJobStatus))
      return null;

    // Another worker already claimed it. Returning null prevents the
    // background dispatch and the sweep from running the same job twice.
    if (current.status === "running") return null;

    const updated = yield* db
      .update(schema.tenantJob)
      .set({
        status: "running",
        // `claims` is the fencing token. It is deliberately separate from the
        // failure budget: an interrupted run increments claims without
        // consuming an attempt.
        claims: (Number(current.claims) || 0) + 1,
        startedAt: current.startedAt ?? now,
        completedAt: null,
        updatedAt: now,
        nextAttemptAt: now,
      })
      .where(
        and(
          eq(schema.tenantJob.id, id),
          eq(schema.tenantJob.status, "queued"),
          lte(schema.tenantJob.nextAttemptAt, now),
        ),
      );

    if (updated.affectedRows === 0) return null;

    const [row] = yield* db
      .select()
      .from(schema.tenantJob)
      .where(eq(schema.tenantJob.id, id))
      .limit(1);

    return row ?? null;
  });

const fencedWhere = (claim: TenantJobClaim) =>
  and(
    eq(schema.tenantJob.id, claim.id),
    eq(schema.tenantJob.status, "running"),
    eq(schema.tenantJob.claims, claim.claims),
  );

/** Update the resume checkpoint, but only while this worker owns the claim. */
export const updateTenantJobStep = (
  db: TenantJobDb,
  claim: TenantJobClaim,
  cursor: TenantJobCursor,
  progress: TenantJobProgress,
  now: Date,
): Effect.Effect<void, TenantJobClaimLost | unknown> =>
  Effect.gen(function* () {
    const updated = yield* db
      .update(schema.tenantJob)
      .set({ cursor, progress: { ...progress, updatedAt: now.toISOString() }, updatedAt: now })
      .where(fencedWhere(claim));

    if (updated.affectedRows === 0) return yield* Effect.fail(new TenantJobClaimLost());
  });

/** Extend the lease during a long single call (snapshot, archive build). */
export const heartbeatTenantJob = (
  db: TenantJobDb,
  claim: TenantJobClaim,
  now: Date = new Date(),
): Effect.Effect<void, unknown> =>
  Effect.gen(function* () {
    yield* db
      .update(schema.tenantJob)
      .set({ updatedAt: now })
      .where(fencedWhere(claim));
  });

/**
 * Run a long effect while extending the job lease. The run loop itself writes
 * a heartbeat after every chunk; this covers a single call that can take
 * minutes (pre-restore snapshot, cutover archive encryption).
 */
export const withTenantJobHeartbeat = <A, E, R>(
  db: TenantJobDb,
  claim: TenantJobClaim,
  effect: Effect.Effect<A, E, R>,
  intervalMs = 30_000,
): Effect.Effect<A, E, R> =>
  Effect.gen(function* () {
    const fiber = yield* Effect.forkChild(
      Effect.forever(
        Effect.sleep(intervalMs).pipe(Effect.andThen(heartbeatTenantJob(db, claim))),
      ),
    );

    return yield* Effect.ensuring(effect, Fiber.interrupt(fiber));
  });

export const completeTenantJob = (
  db: TenantJobDb,
  claim: TenantJobClaim,
  result: unknown,
  artifactKey: string | null,
  now: Date,
): Effect.Effect<void, TenantJobClaimLost | unknown> =>
  Effect.gen(function* () {
    const updated = yield* db
      .update(schema.tenantJob)
      .set({
        status: "succeeded",
        result: result ?? null,
        artifactKey,
        lastError: null,
        completedAt: now,
        updatedAt: now,
      })
      .where(fencedWhere(claim));

    if (updated.affectedRows === 0) return yield* Effect.fail(new TenantJobClaimLost());
  });

/**
 * Record a failed attempt. A job under the attempt ceiling goes back to
 * `queued` with exponential backoff and keeps its cursor, so the next sweep
 * resumes instead of starting over. At the ceiling it becomes terminally
 * `failed`.
 */
export const failTenantJobAttempt = (
  db: TenantJobDb,
  job: TenantJobRow,
  error: unknown,
  now: Date,
): Effect.Effect<TenantJobRow | null, unknown> =>
  Effect.gen(function* () {
    const lastError = describeJobError(error);
    // A row written by an older runner may not have an attempt count; treat it
    // as the first failed attempt rather than producing an invalid backoff.
    const attempts = (Number.isFinite(job.attempts) ? job.attempts : 0) + 1;
    const terminal = attempts >= TENANT_JOB_MAX_ATTEMPTS;
    const status: TenantJobStatus = terminal ? "failed" : "queued";
    const nextAttemptAt = terminal ? now : new Date(now.getTime() + retryDelayMs(attempts));

    const updated = yield* db
      .update(schema.tenantJob)
      .set({
        status,
        attempts,
        lastError,
        completedAt: terminal ? now : null,
        nextAttemptAt,
        updatedAt: now,
      })
      .where(fencedWhere(job));

    if (updated.affectedRows === 0) return null;

    yield* recordAudit(db, job, auditAction(job, "failed"), {
      lastError,
      terminal,
      nextAttemptAt: nextAttemptAt.toISOString(),
    });

    return { ...job, status, attempts, lastError, completedAt: terminal ? now : null, nextAttemptAt };
  });

export type TenantJobHandler = (job: TenantJobRow) => Effect.Effect<unknown, unknown, R2>;

export type TenantJobHandlers = Partial<Record<TenantJobKind, TenantJobHandler>>;

export type TenantJobRunOptions = {
  readonly handlers: TenantJobHandlers;
  readonly now?: Date;
  /** Best-effort cleanup after a success or terminal failure. */
  readonly onTerminal?: (job: TenantJobRow) => Effect.Effect<void, unknown, R2>;
};

/**
 * Run a claimed job to completion. The handler owns the resumable steps and
 * must commit its cursor before returning; a defect or failure leaves the row
 * `running` for the sweep when the process dies, or is retried directly here.
 */
export const runTenantJob = (
  db: EnterpriseDb,
  jobId: string,
  options: TenantJobRunOptions,
): Effect.Effect<TenantJobRow | null, unknown, R2> =>
  Effect.gen(function* () {
    const now = options.now ?? new Date();
    const job = yield* claimTenantJob(db, jobId, now);

    if (!job) return null;

    const handler = options.handlers[job.kind as TenantJobKind];

    if (!handler)
      return yield* failTenantJobAttempt(
        db,
        job,
        new Error(`No handler is registered for ${job.kind} jobs`),
        now,
      );

    yield* recordAudit(db, job, auditAction(job, "started"), { attempts: job.attempts });

    const outcome = yield* handler(job).pipe(
      Effect.map((result) => ({ ok: true as const, result })),
      // A shutdown interrupt must leave the row resumable rather than mark it
      // failed; the next sweep treats it as stale.
      Effect.catchCauseIf(
        (cause) => !Cause.hasInterrupts(cause),
        (cause) => Effect.succeed({ ok: false as const, error: Cause.squash(cause) }),
      ),
    );

    if (!outcome.ok) {
      if (
        outcome.error instanceof TenantJobClaimLost ||
        (typeof outcome.error === "object" &&
          outcome.error !== null &&
          "_tag" in outcome.error &&
          outcome.error._tag === "TenantJobClaimLost")
      )
        return null;

      const failed = yield* failTenantJobAttempt(db, job, outcome.error, now);

      if (failed?.status === "failed" && options.onTerminal)
        yield* options.onTerminal(failed).pipe(
          Effect.catch((error) =>
            Effect.logWarning("Tenant job terminal cleanup failed", { jobId: job.id, error }),
          ),
        );

      return failed;
    }

    const artifactKey = (outcome.result as { readonly artifactKey?: unknown })?.artifactKey;

    const completed = yield* completeTenantJob(
      db,
      job,
      outcome.result,
      typeof artifactKey === "string" ? artifactKey : null,
      now,
    ).pipe(
      Effect.match({
        onFailure: () => false,
        onSuccess: () => true,
      }),
    );

    if (!completed) return null;

    if (options.onTerminal)
      yield* options.onTerminal(job).pipe(
        Effect.catch((error) =>
          Effect.logWarning("Tenant job terminal cleanup failed", { jobId: job.id, error }),
        ),
      );

    yield* recordAudit(db, job, auditAction(job, "succeeded"), {
      // The result is a JSON-shaped summary; normalise it so a Date or other
      // non-JSON value cannot leak into the audit column.
      result: structuredClone(outcome.result ?? null) as Schema.Json,
    });

    return { ...job, status: "succeeded" as const };
  });

export type TenantJobSweepResult = {
  readonly claimed: number;
  readonly succeeded: number;
  readonly failed: number;
  readonly retried: number;
  readonly recovered: number;
};

/**
 * Recover crashed jobs and run due ones. This is the backstop that makes a
 * job durable: the background delivery queue is process-local, so a restart
 * leaves a stale `running` row that this sweep requeues, and a queued row that
 * was never dispatched is simply picked up here.
 */
export const runTenantJobSweep = (
  db: EnterpriseDb,
  options: TenantJobRunOptions & {
    readonly maxJobs?: number;
    readonly concurrency?: number;
    readonly staleAfterMs?: number;
  },
): Effect.Effect<TenantJobSweepResult, unknown, R2> =>
  Effect.gen(function* () {
    const now = options.now ?? new Date();
    const staleAfter = options.staleAfterMs ?? TENANT_JOB_STALE_AFTER_MS;
    const cutoff = new Date(now.getTime() - staleAfter);

    let recovered = 0;
    let retried = 0;

    const stale = yield* db
      .select()
      .from(schema.tenantJob)
      .where(
        and(
          eq(schema.tenantJob.status, "running"),
          lt(schema.tenantJob.updatedAt, cutoff),
        ),
      )
      .limit(TENANT_JOB_SWEEP_BATCH);

    for (const job of stale) {
      // The predicate is the lease: a worker that completed or heartbeated
      // between the select and this update must not be resurrected.
      const lease = and(
        eq(schema.tenantJob.id, job.id),
        eq(schema.tenantJob.status, "running"),
        lt(schema.tenantJob.updatedAt, cutoff),
      );

      const exhausted = job.attempts >= TENANT_JOB_MAX_ATTEMPTS;
      const claimExhausted = job.claims >= TENANT_JOB_MAX_CLAIMS;

      if (exhausted || claimExhausted) {
        const lastError = claimExhausted
          ? "The job was interrupted too many times to resume safely. Start it again."
          : "The job stopped responding before it completed.";

        const updated = yield* db
          .update(schema.tenantJob)
          .set({
            status: "failed",
            lastError,
            completedAt: now,
            updatedAt: now,
          })
          .where(lease);

        if (updated.affectedRows === 0) continue;

        yield* recordAudit(db, job, auditAction(job, "failed"), {
          lastError,
          terminal: true,
        });
        recovered++;
      } else {
        const updated = yield* db
          .update(schema.tenantJob)
          .set({
            status: "queued",
            lastError: "The job stopped responding before it completed; retrying from its checkpoint.",
            nextAttemptAt: now,
            updatedAt: now,
          })
          .where(lease);

        if (updated.affectedRows === 0) continue;

        // `recovered` counts this requeue; `retried` is reserved for a run
        // attempt that fails and is requeued, so one cycle is not counted twice.
        recovered++;
      }
    }

    const due = yield* db
      .select()
      .from(schema.tenantJob)
      .where(
        and(eq(schema.tenantJob.status, "queued"), lte(schema.tenantJob.nextAttemptAt, now)),
      )
      .orderBy(asc(schema.tenantJob.nextAttemptAt))
      .limit(Math.max(1, Math.min(options.maxJobs ?? TENANT_JOB_SWEEP_BATCH, 100)));

    let claimed = 0;
    let succeeded = 0;
    let failed = 0;

    yield* Effect.forEach(
      due,
      (job) =>
        runTenantJob(db, job.id, options).pipe(
          Effect.map((result) => {
            if (result) {
              claimed++;

              if (result.status === "succeeded") succeeded++;
              else if (result.status === "queued") retried++;
              else failed++;
            }

            return undefined;
          }),
          Effect.catch((error) =>
            Effect.logError("Tenant job sweep item failed", { jobId: job.id, error }),
          ),
        ),
      { concurrency: options.concurrency ?? 2, discard: true },
    );

    return { claimed, succeeded, failed, retried, recovered };
  });

/** The literal list is shared with the wire contract. */
export const TENANT_JOB_KIND_VALUES = TENANT_JOB_KINDS;
