import { AuditId, BackupId } from "@mattrax/crypto";
import type { Schema } from "effect";
import { Data, Effect } from "effect";
import { and, desc, eq, inArray, lt } from "drizzle-orm";
import { R2, schema } from "@mattrax/enterprise-core";
import { TENANT_IMPORT_MAX_BYTES } from "@mattrax/enterprise-domain";
import { artifactManifestKey, deleteArtifact, readArtifact } from "./artifact.ts";
import { initialExportWriteState, writeExportStep } from "./tenantExportWriter.ts";
import type { ExportWriteState } from "./tenantExportWriter.ts";
import { exportTotals } from "./tenantExportStream.ts";
import { enqueueTenantJob, runTenantJob, updateTenantJobStep } from "./jobs.ts";
import type { TenantJobRow } from "./jobs.ts";
import type { EnterpriseDb, EnterpriseOrganization } from "../schema.ts";

/** Default age after which a non-pinned run and its R2 object are deleted. */
export const BACKUP_RUN_RETENTION_DAYS = 30;

/** Tenants backed up in parallel by the scheduled handler. */
export const BACKUP_CONCURRENCY = 4;

/** Caps how much of a failure can reach the database/UI. */
export const BACKUP_ERROR_MAX_LENGTH = 500;

const day = 24 * 60 * 60 * 1000;

const chunk = <T>(values: ReadonlyArray<T>, size: number): T[][] => {
  const chunks: T[][] = [];

  for (let index = 0; index < values.length; index += size)
    chunks.push(values.slice(index, index + size));

  return chunks;
};

export type BackupTrigger = "scheduled" | "manual";

export type BackupRetention = "default" | "pinned";

export type BackupStatus = "running" | "succeeded" | "failed";

export type TenantBackupRun = {
  id: string;
  status: BackupStatus;
  trigger: BackupTrigger;
  retention: BackupRetention;
  r2Key: string | null;
  sizeBytes: number | null;
  startedAt: Date;
  completedAt: Date | null;
  error: string | null;
};

export const backupRunFromRow = (row: {
  readonly id: string;
  readonly status: BackupStatus;
  readonly trigger: BackupTrigger;
  readonly retention: BackupRetention;
  readonly r2Key?: string | null;
  readonly sizeBytes?: number | null;
  readonly startedAt: Date;
  readonly completedAt?: Date | null;
  readonly error?: string | null;
}): TenantBackupRun => ({
  id: row.id,
  status: row.status,
  trigger: row.trigger,
  retention: row.retention,
  r2Key: row.r2Key ?? null,
  sizeBytes: row.sizeBytes ?? null,
  startedAt: row.startedAt,
  completedAt: row.completedAt ?? null,
  error: row.error ?? null,
});

/** A backup run cannot perform the requested action in its current state. */
export class BackupActionError extends Data.TaggedError("BackupActionError")<{
  readonly reason: "not_found" | "running" | "not_restorable" | "storage" | "database";
  readonly message: string;
}> {}

const toBackupActionError = (cause: unknown): BackupActionError =>
  cause instanceof BackupActionError
    ? cause
    : new BackupActionError({
        reason: "database",
        message: "Could not update the backup record",
      });

export type BackupActor = {
  readonly accountId: string;
  readonly email: string;
};

export type TenantBackupResult = {
  readonly id: string;
  readonly organizationId: string;
  readonly status: "succeeded" | "failed";
  readonly trigger: BackupTrigger;
  readonly retention: BackupRetention;
  readonly r2Key: string | null;
  readonly sizeBytes: number | null;
  readonly startedAt: Date;
  readonly completedAt: Date;
  readonly error: string | null;
};

export type RunTenantBackupOptions = {
  /** Injectable clock for tests and deterministic keys. */
  readonly now?: Date;
  /** `pinned` runs opt out of age-based pruning. Defaults to `default`. */
  readonly retention?: BackupRetention;
  /** Owner who triggered a manual run, recorded in the audit log. */
  readonly actor?: BackupActor;
};

/**
 * Deterministic, tenant-scoped object prefix. The job writes bounded parts
 * under this prefix and finishes with `manifest.json`, so the row's `r2Key`
 * is always a key a reader can hand to {@link readArtifact}.
 */
export const backupObjectPrefix = (
  organizationId: string,
  startedAt: Date,
  runId?: string,
): string =>
  `backups/${organizationId}/${startedAt.toISOString().replaceAll(/[:.]/g, "-")}${
    runId ? `-${runId}` : ""
  }`;

export const backupObjectKey = (organizationId: string, startedAt: Date, runId?: string): string =>
  artifactManifestKey(backupObjectPrefix(organizationId, startedAt, runId));

/** Download name shown for a run; the settings page uses the manifest's value. */
export const backupFilename = (organization: EnterpriseOrganization, startedAt: Date): string =>
  `tenant-${organization.slug
    .toLowerCase()
    .replaceAll(/[^a-z0-9._-]+/g, "-")
    .replaceAll(/^-+|-+$/g, "")
    .slice(0, 64) || "tenant"}-backup-${startedAt.toISOString().slice(0, 10)}.json`;

/**
 * Redact the obvious secrets before a failure is persisted. The same rules as
 * request logging: no emails and no long opaque tokens. Errors are truncated
 * so a provider response cannot bloat the table or the settings page.
 */
export const describeBackupError = (cause: unknown): string => {
  const error = cause instanceof Error ? cause : undefined;
  const text = error ? `${error.name}: ${error.message}` : String(cause);

  return text
    .replaceAll(/[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,}/g, "[email]")
    .replaceAll(/\b[A-Za-z0-9+/=_-]{32,}\b/g, "[redacted]")
    .slice(0, BACKUP_ERROR_MAX_LENGTH);
};

const recordAudit = (
  db: EnterpriseDb,
  organizationId: string,
  action: string,
  metadata: Record<string, Schema.Json>,
  actor?: BackupActor,
): Effect.Effect<void, never> =>
  Effect.gen(function* () {
    yield* db.insert(schema.auditLog).values({
      id: AuditId.make(),
      organizationId,
      actorAccountId: actor?.accountId ?? null,
      actorEmail: actor?.email ?? null,
      actorType: actor ? "account" : "system",
      category: actor ? "account" : "system",
      action,
      targetType: "organization",
      targetId: organizationId,
      metadata,
      createdAt: new Date(),
    });
  }).pipe(
    // Audit is secondary to the backup: a transient write failure must not
    // turn a successful upload into a failed run.
    Effect.catch((error) =>
      Effect.logError("Backup audit write failed", { organizationId, error }),
    ),
    Effect.asVoid,
  );

export type CreatedBackupRun = {
  readonly run: TenantBackupRun;
  readonly row: typeof schema.backupRun.$inferSelect;
};

/** Insert the run row before any work so the settings page shows the attempt. */
export const createTenantBackupRun = (
  db: EnterpriseDb,
  organizationId: string,
  trigger: BackupTrigger,
  options: RunTenantBackupOptions = {},
): Effect.Effect<CreatedBackupRun, unknown> =>
  Effect.gen(function* () {
    const startedAt = options.now ?? new Date();
    const retention = options.retention ?? "default";
    const runId = BackupId.make();

    yield* db.insert(schema.backupRun).values({
      id: runId,
      organizationId,
      status: "running",
      r2Key: null,
      sizeBytes: null,
      startedAt,
      completedAt: null,
      error: null,
      trigger,
      retention,
    });

    return {
      row: {
        id: runId,
        organizationId,
        status: "running" as const,
        r2Key: null,
        sizeBytes: null,
        startedAt,
        completedAt: null,
        error: null,
        trigger,
        retention,
      },
      run: backupRunFromRow({
        id: runId,
        status: "running",
        trigger,
        retention,
        r2Key: null,
        sizeBytes: null,
        startedAt,
        completedAt: null,
        error: null,
      }),
    };
  });

const finishRun = (
  db: EnterpriseDb,
  organizationId: string,
  run: TenantBackupRun,
  patch: {
    readonly status: "succeeded" | "failed";
    readonly r2Key: string | null;
    readonly sizeBytes: number | null;
    readonly completedAt: Date;
    readonly error: string | null;
  },
): Effect.Effect<TenantBackupResult, unknown> =>
  Effect.gen(function* () {
    yield* db
      .update(schema.backupRun)
      .set({
        status: patch.status,
        r2Key: patch.r2Key,
        sizeBytes: patch.sizeBytes,
        completedAt: patch.completedAt,
        error: patch.error,
      })
      .where(eq(schema.backupRun.id, run.id));

    return {
      id: run.id,
      organizationId,
      status: patch.status,
      trigger: run.trigger,
      retention: run.retention,
      r2Key: patch.r2Key,
      sizeBytes: patch.sizeBytes,
      startedAt: run.startedAt,
      completedAt: patch.completedAt,
      error: patch.error,
    } satisfies TenantBackupResult;
  });

type BackupArtifactState = {
  readonly artifactKey: string;
  readonly sizeBytes: number;
  readonly export: ExportWriteState;
};

/**
 * Stream the bundle to R2 in bounded parts. `onStep` lets a job persist its
 * checkpoint after each part; the synchronous helper omits it and simply keeps
 * looping, which is what existing callers expect.
 */
export const runBackupArtifact = (
  db: EnterpriseDb,
  organization: EnterpriseOrganization,
  run: TenantBackupRun,
  options: {
    readonly now?: Date;
    readonly state?: ExportWriteState;
    readonly onStep?: (state: ExportWriteState) => Effect.Effect<void, unknown>;
  } = {},
): Effect.Effect<BackupArtifactState, unknown, R2> =>
  Effect.gen(function* () {
    const r2 = yield* R2;
    const prefix = backupObjectPrefix(organization.id, run.startedAt, run.id);
    let state =
      options.state ??
      initialExportWriteState(
        organization,
        options.now ?? new Date(),
        backupFilename(organization, run.startedAt),
      );

    for (;;) {
      const step = yield* writeExportStep(
        db,
        organization,
        {},
        r2,
        prefix,
        state,
        options.now ?? new Date(),
        TENANT_IMPORT_MAX_BYTES,
      );

      state = step.state;

      if (options.onStep) yield* options.onStep(state);

      if (step.done) break;
    }

    return {
      artifactKey: artifactManifestKey(prefix),
      sizeBytes: state.bytes,
      export: state,
    };
  });

/**
 * Back up one tenant. Kept as a synchronous helper for existing callers and
 * tests; the durable HTTP/scheduled path queues a job that calls
 * {@link runTenantBackupJob} instead.
 */
export const runTenantBackup = (
  db: EnterpriseDb,
  organizationId: string,
  trigger: BackupTrigger,
  options: RunTenantBackupOptions = {},
): Effect.Effect<TenantBackupResult, unknown, R2> =>
  Effect.gen(function* () {
    const created = yield* createTenantBackupRun(db, organizationId, trigger, options);

    const organization = yield* db.query.organization.findFirst({
      where: { id: organizationId },
    });

    if (!organization) {
      const completedAt = options.now ?? new Date();
      const error = "Tenant not found";
      const result = yield* finishRun(db, organizationId, created.run, {
        status: "failed",
        r2Key: null,
        sizeBytes: null,
        completedAt,
        error,
      });

      yield* recordAudit(db, organizationId, "backup.failed", { trigger, error }, options.actor);

      return result;
    }

    const built = yield* runBackupArtifact(db, organization, created.run, {
      now: options.now,
    }).pipe(
      Effect.map((value) => ({ ok: true as const, value })),
      Effect.catch((error) =>
        Effect.succeed({ ok: false as const, error: describeBackupError(error) }),
      ),
    );

    if (!built.ok) {
      const completedAt = options.now ?? new Date();
      const result = yield* finishRun(db, organizationId, created.run, {
        status: "failed",
        r2Key: null,
        sizeBytes: null,
        completedAt,
        error: built.error,
      });

      yield* recordAudit(
        db,
        organizationId,
        "backup.failed",
        { trigger, error: built.error },
        options.actor,
      );

      return result;
    }

    const completedAt = options.now ?? new Date();
    const result = yield* finishRun(db, organizationId, created.run, {
      status: "succeeded",
      r2Key: built.value.artifactKey,
      sizeBytes: built.value.sizeBytes,
      completedAt,
      error: null,
    });

    yield* recordAudit(
      db,
      organizationId,
      "backup.succeeded",
      { trigger, sizeBytes: built.value.sizeBytes, key: built.value.artifactKey },
      options.actor,
    );

    return result;
  });

const markRunRunning = (db: EnterpriseDb, runId: string): Effect.Effect<void, unknown> =>
  Effect.gen(function* () {
    yield* db
      .update(schema.backupRun)
      .set({ status: "running", error: null, completedAt: null })
      .where(eq(schema.backupRun.id, runId));
  });

const markRunFailed = (
  db: EnterpriseDb,
  runId: string,
  error: string,
  now: Date,
): Effect.Effect<void, unknown> =>
  Effect.gen(function* () {
    yield* db
      .update(schema.backupRun)
      .set({ status: "failed", error, completedAt: now })
      .where(eq(schema.backupRun.id, runId));
  });

/**
 * Drive one durable backup job from its checkpoint. Each loop iteration writes
 * one bounded page and commits the job cursor, so a restart re-reads only the
 * page that was in flight.
 */
export const runTenantBackupJob = (
  db: EnterpriseDb,
  job: TenantJobRow,
  now: Date,
): Effect.Effect<{ artifactKey: string; backupId: string; sizeBytes: number }, unknown, R2> =>
  Effect.gen(function* () {
    const runId = job.subjectId;
    const [runRow] = runId
      ? yield* db.select().from(schema.backupRun).where(eq(schema.backupRun.id, runId)).limit(1)
      : [];

    if (!runRow) throw new Error("The backup run row is missing");

    const organization = yield* db.query.organization.findFirst({
      where: { id: job.organizationId },
    });

    if (!organization) throw new Error("Tenant not found");

    yield* markRunRunning(db, runRow.id);

    const input = (job.input ?? {}) as { readonly trigger?: BackupTrigger; readonly retention?: BackupRetention };
    const run = backupRunFromRow({
      ...runRow,
      trigger: input.trigger ?? runRow.trigger,
      retention: input.retention ?? runRow.retention,
      status: "running",
    });

    const cursorState = (job.cursor as { readonly state?: { readonly export?: ExportWriteState } } | null)
      ?.state?.export;

    const totals = yield* exportTotals(db, organization.id);

    const built = yield* runBackupArtifact(db, organization, run, {
      now,
      ...(cursorState ? { state: cursorState } : {}),
      onStep: (state) =>
        updateTenantJobStep(
          db,
          job,
          {
            phase: "export",
            parts: state.parts,
            bytes: state.bytes,
            state: { export: state },
          },
          { phase: state.section, processed: state.processed, total: totals.total },
          now,
        ),
    }).pipe(
      Effect.tapError((error) => markRunFailed(db, run.id, describeBackupError(error), now)),
    );

    yield* db
      .update(schema.backupRun)
      .set({
        status: "succeeded",
        r2Key: built.artifactKey,
        sizeBytes: built.sizeBytes,
        completedAt: now,
        error: null,
      })
      .where(eq(schema.backupRun.id, run.id));

    return { artifactKey: built.artifactKey, backupId: run.id, sizeBytes: built.sizeBytes };
  });

/** Queue a backup and return the job id plus the run the UI lists. */
export const enqueueTenantBackup = (
  db: EnterpriseDb,
  organizationId: string,
  trigger: BackupTrigger,
  options: RunTenantBackupOptions = {},
): Effect.Effect<{ jobId: string; run: TenantBackupRun }, unknown> =>
  Effect.gen(function* () {
    const created = yield* createTenantBackupRun(db, organizationId, trigger, options);
    const job = yield* enqueueTenantJob(db, {
      organizationId,
      kind: "backup",
      input: { trigger, retention: created.run.retention },
      requestedByAccountId: options.actor?.accountId ?? null,
      subjectId: created.run.id,
      ...(options.now === undefined ? {} : { now: options.now }),
    });

    return { jobId: job.id, run: created.run };
  });

export type PruneBackupsResult = {
  /** Backup rows deleted by age. */
  readonly runsDeleted: number;
  /** R2 objects deleted alongside those rows. */
  readonly objectsDeleted: number;
};

/**
 * Delete non-pinned runs older than `retentionDays`, removing the R2 object
 * before the row so a failed object delete does not orphan the only pointer to
 * it. A retention of `0` disables pruning.
 */
export const pruneBackups = (
  db: EnterpriseDb,
  options: { readonly now?: Date; readonly retentionDays?: number } = {},
): Effect.Effect<PruneBackupsResult, unknown, R2> =>
  Effect.gen(function* () {
    const r2 = yield* R2;
    const retentionDays = options.retentionDays ?? BACKUP_RUN_RETENTION_DAYS;

    if (retentionDays <= 0) return { runsDeleted: 0, objectsDeleted: 0 };

    const cutoff = new Date((options.now ?? new Date()).getTime() - retentionDays * day);

    const stale = yield* db
      .select()
      .from(schema.backupRun)
      .where(
        and(lt(schema.backupRun.startedAt, cutoff), eq(schema.backupRun.retention, "default")),
      );

    if (stale.length === 0) return { runsDeleted: 0, objectsDeleted: 0 };

    let objectsDeleted = 0;
    let objectDeleteFailed = false;
    const keys = stale.flatMap((run) => (run.r2Key ? [run.r2Key] : []));

    for (const batch of chunk(keys, 50)) {
      const removed = yield* Effect.forEach(
        batch,
        (key) =>
          deleteArtifact(r2, key).pipe(
            Effect.as(1),
            // Keep the rows when the object cannot be removed so a later sweep
            // can retry instead of silently losing track of the bytes.
            Effect.catch((error) =>
              Effect.logError("Backup object retention failed", { error }).pipe(
                Effect.tap(() =>
                  Effect.sync(() => {
                    objectDeleteFailed = true;
                  }),
                ),
                Effect.as(0),
              ),
            ),
          ),
        { concurrency: 4 },
      );

      objectsDeleted += removed.reduce((total, value) => total + value, 0);
    }

    // A partial object deletion leaves rows in place; the next daily sweep
    // retries the whole batch rather than orphaning bytes.
    if (objectDeleteFailed) return { runsDeleted: 0, objectsDeleted };

    const deletable = stale.map((run) => run.id);

    if (deletable.length > 0)
      yield* db.delete(schema.backupRun).where(inArray(schema.backupRun.id, deletable));

    return { runsDeleted: deletable.length, objectsDeleted };
  });

export type ScheduledBackupsResult = {
  readonly tenants: number;
  readonly succeeded: number;
  readonly failed: number;
  /** Failed runs skipped so the rest of the fleet still backed up. */
  readonly skipped: number;
  readonly purgedRuns: number;
  readonly purgedObjects: number;
};

/**
 * Daily sweep: queue a durable backup per tenant and run the queued jobs with
 * bounded concurrency. A crash leaves a queued/running row for the job sweep,
 * rather than losing the tenant entirely.
 */
export const runScheduledBackups = (
  db: EnterpriseDb,
  options: {
    readonly now?: Date;
    readonly concurrency?: number;
    readonly retentionDays?: number;
  } = {},
): Effect.Effect<ScheduledBackupsResult, unknown, R2> =>
  Effect.gen(function* () {
    const now = options.now ?? new Date();
    // A killed isolate can leave a run stuck in `running` forever, which makes
    // the dashboard claim a backup is still in progress. Reconcile old rows
    // only when no durable job still owns the run: a genuinely streaming
    // backup must not be failed under it.
    const runningCutoff = new Date(now.getTime() - 2 * 60 * 60 * 1000);
    const activeJobs = yield* db
      .select({ subjectId: schema.tenantJob.subjectId })
      .from(schema.tenantJob)
      .where(
        and(
          eq(schema.tenantJob.kind, "backup"),
          inArray(schema.tenantJob.status, ["queued", "running"]),
        ),
      );
    const activeRunIds = new Set(
      activeJobs.flatMap((job) => (job.subjectId ? [job.subjectId] : [])),
    );
    const staleRuns = yield* db
      .select({ id: schema.backupRun.id })
      .from(schema.backupRun)
      .where(
        and(eq(schema.backupRun.status, "running"), lt(schema.backupRun.startedAt, runningCutoff)),
      );

    for (const run of staleRuns) {
      if (activeRunIds.has(run.id)) continue;

      yield* db
        .update(schema.backupRun)
        .set({
          status: "failed",
          completedAt: now,
          error: "Backup was interrupted before it completed.",
        })
        .where(eq(schema.backupRun.id, run.id));
    }

    const organizations = yield* db
      .select({ id: schema.organization.id })
      .from(schema.organization);

    const queued = yield* Effect.forEach(
      organizations,
      (organization) =>
        enqueueTenantBackup(db, organization.id, "scheduled", { now }).pipe(
          Effect.map((value) => value.jobId),
          Effect.catch((error) =>
            Effect.logError("Could not queue a scheduled tenant backup", {
              organizationId: organization.id,
              error,
            }).pipe(Effect.as(null)),
          ),
        ),
      { concurrency: options.concurrency ?? BACKUP_CONCURRENCY },
    );

    const jobIds = queued.filter((id): id is string => id !== null);

    const results = yield* Effect.forEach(
      jobIds,
      (jobId) =>
        runTenantJob(db, jobId, {
          now,
          handlers: { backup: (job) => runTenantBackupJob(db, job, now) },
        }).pipe(
          Effect.map((job) => job?.status === "succeeded"),
          Effect.catch((error) =>
            Effect.logError("Scheduled tenant backup job failed", { jobId, error }).pipe(
              Effect.as(false),
            ),
          ),
        ),
      { concurrency: options.concurrency ?? BACKUP_CONCURRENCY },
    );

    const succeeded = results.filter(Boolean).length;
    const failed = results.length - succeeded;

    const pruned = yield* pruneBackups(db, {
      now,
      retentionDays: options.retentionDays,
    });

    return {
      tenants: organizations.length,
      succeeded,
      failed,
      skipped: failed,
      purgedRuns: pruned.runsDeleted,
      purgedObjects: pruned.objectsDeleted,
    };
  });

/**
 * Recent runs for one tenant, newest first. The API only needs a bounded list;
 * the settings card never pages through full backup history.
 */
export const listTenantBackups = (
  db: EnterpriseDb,
  organizationId: string,
  limit = 20,
): Effect.Effect<Array<TenantBackupRun>, unknown, never> =>
  Effect.gen(function* () {
    const rows = yield* db
      .select()
      .from(schema.backupRun)
      .where(eq(schema.backupRun.organizationId, organizationId))
      .orderBy(desc(schema.backupRun.startedAt))
      .limit(Math.max(1, Math.min(limit, 100)));

    return rows.map(backupRunFromRow);
  });

/**
 * Pin or unpin one run, so the age-based prune keeps it (or stops keeping it).
 * Scoped by organization: an id from another tenant looks missing.
 */
export const setBackupRetention = (
  db: EnterpriseDb,
  organizationId: string,
  backupId: string,
  retention: BackupRetention,
  actor?: BackupActor,
): Effect.Effect<TenantBackupRun, BackupActionError, never> =>
  Effect.gen(function* () {
    const run = yield* db.query.backupRun.findFirst({
      where: { id: backupId, organizationId },
    });

    if (!run)
      return yield* Effect.fail(
        new BackupActionError({ reason: "not_found", message: "Backup not found" }),
      );

    if (run.status === "running")
      return yield* Effect.fail(
        new BackupActionError({
          reason: "running",
          message: "Wait for the backup to finish before changing its retention",
        }),
      );

    yield* db
      .update(schema.backupRun)
      .set({ retention })
      .where(
        and(eq(schema.backupRun.id, backupId), eq(schema.backupRun.organizationId, organizationId)),
      );

    yield* recordAudit(
      db,
      organizationId,
      retention === "pinned" ? "backup.pinned" : "backup.unpinned",
      { backupId },
      actor,
    );

    return backupRunFromRow({ ...run, retention });
  }).pipe(Effect.mapError(toBackupActionError));

/**
 * Delete one run and its R2 object. Runs in progress are refused so a delete
 * cannot race the upload that would recreate the row. The object is removed
 * first: a storage failure keeps the row (and therefore the pointer) so the
 * operator can retry instead of leaking an untracked object.
 */
export const deleteBackupRun = (
  db: EnterpriseDb,
  organizationId: string,
  backupId: string,
  actor?: BackupActor,
): Effect.Effect<{ readonly deleted: boolean }, BackupActionError, R2> =>
  Effect.gen(function* () {
    const r2 = yield* R2;
    const run = yield* db.query.backupRun.findFirst({
      where: { id: backupId, organizationId },
    });

    if (!run) return { deleted: false };

    if (run.status === "running")
      return yield* Effect.fail(
        new BackupActionError({
          reason: "running",
          message: "Wait for the backup to finish before deleting it",
        }),
      );

    if (run.r2Key)
      yield* deleteArtifact(r2, run.r2Key).pipe(
        Effect.mapError(
          (cause) =>
            new BackupActionError({
              reason: "storage",
              message: `Could not delete the backup object: ${describeBackupError(cause)}`,
            }),
        ),
      );

    yield* db
      .delete(schema.backupRun)
      .where(
        and(eq(schema.backupRun.id, backupId), eq(schema.backupRun.organizationId, organizationId)),
      );

    yield* recordAudit(
      db,
      organizationId,
      "backup.deleted",
      { backupId, sizeBytes: run.sizeBytes },
      actor,
    );

    return { deleted: true };
  }).pipe(Effect.mapError(toBackupActionError));

/**
 * Read a restorable run's bundle. The caller has already checked tenant
 * ownership of the run; this only loads and decodes the bytes (including every
 * part of a chunked artifact).
 */
export const readTenantBackup = (
  db: EnterpriseDb,
  organizationId: string,
  backupId: string,
): Effect.Effect<{ readonly run: TenantBackupRun; readonly text: string }, BackupActionError, R2> =>
  Effect.gen(function* () {
    const r2 = yield* R2;
    const run = yield* db.query.backupRun.findFirst({
      where: { id: backupId, organizationId },
    });

    if (!run)
      return yield* Effect.fail(
        new BackupActionError({ reason: "not_found", message: "Backup not found" }),
      );

    if (run.status !== "succeeded" || !run.r2Key)
      return yield* Effect.fail(
        new BackupActionError({
          reason: "not_restorable",
          message: "Only a successful backup can be restored",
        }),
      );

    const read = yield* readArtifact(r2, run.r2Key).pipe(
      Effect.mapError((cause) =>
        cause._tag === "R2FileNotFound"
          ? new BackupActionError({
              reason: "not_restorable",
              message: "The backup object is no longer available",
            })
          : new BackupActionError({
              reason: "storage",
              message: `Could not read the backup object: ${describeBackupError(cause)}`,
            }),
      ),
    );

    return { run: backupRunFromRow(run), text: read.text };
  }).pipe(Effect.mapError(toBackupActionError));
