import { and, eq, inArray } from "drizzle-orm";
import type { AnyColumn, Table } from "drizzle-orm";
import type { EffectDrizzleQueryError } from "drizzle-orm/effect-core/errors";
import { Effect } from "effect";
import type { EnterpriseDb } from "./db.ts";

/** A tenant-scoped table with the two columns every ownership check reads. */
export type TenantOwnedTable = Table & {
  readonly id: AnyColumn;
  readonly organizationId: AnyColumn;
};

/**
 * Assert that every id names a row in `tenantId`.
 *
 * Duplicate ids are counted once: a caller that expands a selection must not
 * fail because the same device appeared in two groups. The caller supplies the
 * error because each resource has its own public message and status; the query
 * and the tenant boundary are the same everywhere.
 */
export const assertTenantOwnsIds = <E>(
  db: Pick<EnterpriseDb, "select">,
  table: TenantOwnedTable,
  tenantId: string,
  ids: ReadonlyArray<string>,
  errorFactory: () => E,
): Effect.Effect<void, E | EffectDrizzleQueryError> =>
  Effect.gen(function* () {
    const uniqueIds = [...new Set(ids)];

    if (uniqueIds.length === 0) return;

    const rows = yield* db
      .select({ id: table.id })
      .from(table)
      .where(and(eq(table.organizationId, tenantId), inArray(table.id, uniqueIds)));

    if (rows.length !== uniqueIds.length) return yield* Effect.fail(errorFactory());
  });
