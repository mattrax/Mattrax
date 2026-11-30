import type { SQL } from "drizzle-orm";
import type { AnyMySqlTable } from "drizzle-orm/mysql-core";
import { Effect } from "effect";
import type { EnterpriseDb } from "../../schema.ts";

/** Milliseconds in one UTC day. */
export const DAY_MS = 24 * 60 * 60 * 1000;

/** Maximum rows changed by one maintenance statement. */
export const MAINTENANCE_DELETE_BATCH_SIZE = 500;

/**
 * Drain a retention predicate without materialising every expired id or
 * holding one unbounded delete lock. MySQL reports the exact deleted count,
 * so a short batch is also the termination condition.
 */
export const deleteExpiredInBatches = (
  db: EnterpriseDb,
  table: AnyMySqlTable,
  where: SQL,
): Effect.Effect<number, unknown> =>
  Effect.gen(function* () {
    let deleted = 0;

    while (true) {
      const result = yield* db.delete(table).where(where).limit(MAINTENANCE_DELETE_BATCH_SIZE);
      const affectedRows = Number(result.affectedRows);

      deleted += affectedRows;
      if (affectedRows < MAINTENANCE_DELETE_BATCH_SIZE) return deleted;
    }
  });
