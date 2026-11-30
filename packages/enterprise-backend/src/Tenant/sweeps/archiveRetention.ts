import { and, inArray, isNotNull, lt, or } from "drizzle-orm";
import { Effect } from "effect";
import { Db, schema as s } from "@mattrax/enterprise-core";
import type { R2Bucket } from "@mattrax/enterprise-core";
import { TENANT_DELETION_LOG_RETENTION_DAYS } from "../tenantTeardown.ts";
import { DAY_MS } from "./shared.ts";

export type ArchiveRetentionSweepOptions = {
  /** Injectable clock for tests. Defaults to `new Date()`. */
  readonly now?: Date;
  /**
   * Completed/failed tenant-teardown journal rows older than this many days are
   * deleted. Defaults to 365 so the operator email in the journal is not kept
   * forever. Set to `0` to keep them indefinitely.
   */
  readonly tenantDeletionLogRetentionDays?: number;
  /**
   * Object storage for expired handover and diagnostic archives. When present,
   * the sweep deletes the sealed object before the row. Without it the rows are
   * still pruned where that cannot orphan bytes; a deployment in that position
   * must configure an R2 lifecycle rule on the archive prefixes.
   */
  readonly storage?: R2Bucket;
};

export type ArchiveRetentionSweepResult = {
  /** Completed/failed tenant-teardown journal rows deleted by retention. */
  readonly purgedTenantDeletionLogs: number;
  /** Expired handover archive rows (and objects, when storage is available). */
  readonly purgedHandoverArchives: number;
  /** Expired Windows diagnostic archives and their R2 objects. */
  readonly purgedDiagnosticsArchives: number;
};

/**
 * Retention for short-lived archives and tenant-teardown journals.
 *
 * Once an archive's `expiresAt` passes its download token is dead, and a
 * downloaded handover row has already served its one-time purpose. Delete the
 * object first when storage is available; a failed delete leaves the row for
 * the next run instead of orphaning an object no database row points at. The
 * teardown journal carries the operator email that requested the deletion and
 * survives the tenant row, so it must not be kept forever.
 */
export const runArchiveRetentionSweep = (
  options: ArchiveRetentionSweepOptions = {},
): Effect.Effect<ArchiveRetentionSweepResult, unknown, Db> =>
  Effect.gen(function* () {
    const db = yield* Db;
    const now = options.now ?? new Date();
    const tenantDeletionLogRetentionDays =
      options.tenantDeletionLogRetentionDays ?? TENANT_DELETION_LOG_RETENTION_DAYS;
    const result = {
      purgedTenantDeletionLogs: 0,
      purgedHandoverArchives: 0,
      purgedDiagnosticsArchives: 0,
    };

    // Tenant-teardown journal retention.
    if (tenantDeletionLogRetentionDays > 0) {
      const cutoff = new Date(now.getTime() - tenantDeletionLogRetentionDays * DAY_MS);

      const staleJournals = yield* db
        .select({ id: s.tenantDeletion.id })
        .from(s.tenantDeletion)
        .where(
          and(
            inArray(s.tenantDeletion.status, ["completed", "failed"]),
            lt(s.tenantDeletion.updatedAt, cutoff),
          ),
        )
        .limit(5_000);

      if (staleJournals.length > 0)
        yield* db.delete(s.tenantDeletion).where(
          inArray(
            s.tenantDeletion.id,
            staleJournals.map((row) => row.id),
          ),
        );

      result.purgedTenantDeletionLogs = staleJournals.length;
    }

    // Spent handover archives. Once `expiresAt` passes the download token is
    // dead, and a downloaded row has already served its one-time purpose.
    // Delete the object first when storage is available; a failed delete leaves
    // the row for the next run instead of orphaning an object no database row
    // points at.
    const expiredHandoverArchives = yield* db
      .select({ id: s.deviceHandoverArchive.id, r2Key: s.deviceHandoverArchive.r2Key })
      .from(s.deviceHandoverArchive)
      .where(
        or(
          lt(s.deviceHandoverArchive.expiresAt, now),
          isNotNull(s.deviceHandoverArchive.downloadedAt),
        ),
      )
      .limit(5_000);

    if (expiredHandoverArchives.length > 0) {
      let purgeable = expiredHandoverArchives;
      const storage = options.storage;

      if (storage) {
        const deleted = new Set<string>();

        for (let offset = 0; offset < expiredHandoverArchives.length; offset += 500) {
          const batch = expiredHandoverArchives.slice(offset, offset + 500);
          const failure = yield* Effect.tryPromise({
            try: () => storage.delete(batch.map((row) => row.r2Key)),
            catch: (cause) => cause,
          }).pipe(Effect.match({ onFailure: (cause) => cause, onSuccess: () => undefined }));

          if (failure !== undefined) {
            yield* Effect.logWarning(
              "Failed to delete expired handover archive objects; rows are retried next run",
              { cause: failure },
            );
            continue;
          }

          for (const row of batch) deleted.add(row.id);
        }

        purgeable = expiredHandoverArchives.filter((row) => deleted.has(row.id));
      }

      if (purgeable.length > 0)
        yield* db.delete(s.deviceHandoverArchive).where(
          inArray(
            s.deviceHandoverArchive.id,
            purgeable.map((row) => row.id),
          ),
        );

      result.purgedHandoverArchives = purgeable.length;
    }

    // Expired Windows diagnostic archives. The download token is already dead
    // past `expiresAt`; delete the object first so a failed storage delete
    // leaves the row for the next run instead of orphaning bytes.
    const expiredDiagnostics = yield* db
      .select({ id: s.deviceDiagnosticsArchive.id, r2Key: s.deviceDiagnosticsArchive.r2Key })
      .from(s.deviceDiagnosticsArchive)
      .where(lt(s.deviceDiagnosticsArchive.expiresAt, now))
      .limit(5_000);

    if (expiredDiagnostics.length > 0) {
      // Without a storage binding, deleting a row that still points at an R2
      // object orphans bytes forever. Keep those rows for a deployment that
      // later configures storage; only keyless rows can be pruned safely.
      let purgeable = options.storage
        ? expiredDiagnostics
        : expiredDiagnostics.filter((row) => row.r2Key === null);
      const storage = options.storage;

      if (storage) {
        const keys = expiredDiagnostics.flatMap((row) => (row.r2Key ? [row.r2Key] : []));

        if (keys.length > 0) {
          const failure = yield* Effect.tryPromise({
            try: () => storage.delete(keys),
            catch: (cause) => cause,
          }).pipe(Effect.match({ onFailure: (cause) => cause, onSuccess: () => undefined }));

          if (failure !== undefined) {
            yield* Effect.logWarning(
              "Failed to delete expired diagnostic archives; rows are retried next run",
              { cause: failure },
            );
            purgeable = expiredDiagnostics.filter((row) => row.r2Key === null);
          }
        }
      }

      if (purgeable.length > 0)
        yield* db.delete(s.deviceDiagnosticsArchive).where(
          inArray(
            s.deviceDiagnosticsArchive.id,
            purgeable.map((row) => row.id),
          ),
        );

      result.purgedDiagnosticsArchives = purgeable.length;
    }

    return result;
  });
