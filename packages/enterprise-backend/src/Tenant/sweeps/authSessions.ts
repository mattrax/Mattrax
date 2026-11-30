import { and, asc, eq, gt, inArray, lt, or } from "drizzle-orm";
import { Effect, Schema } from "effect";
import { Db } from "@mattrax/enterprise-core";
import { schema as s } from "../../schema.ts";
import { MAINTENANCE_DELETE_BATCH_SIZE } from "./shared.ts";

export type AuthSessionSweepOptions = {
  /** Injectable clock for tests. Defaults to `new Date()`. */
  readonly now?: Date;
};

export type AuthSessionSweepResult = {
  readonly expiredAuthSessions: number;
};

/**
 * Purge expired auth sessions and their account descriptors.
 *
 * The auth tables are owned by `@yielded/auth`, so they are referenced through
 * the shared schema aliases rather than duplicated table definitions. Their
 * expiry columns are BIGINT epoch milliseconds, not DATETIME, so compare with
 * millis. The expiry-leading index bounds each page to expired rows; keyset on
 * both columns so equal expiry timestamps resume without rescanning.
 */
export const runAuthSessionSweep = (
  options: AuthSessionSweepOptions = {},
): Effect.Effect<AuthSessionSweepResult, unknown, Db> =>
  Effect.gen(function* () {
    const db = yield* Db;
    const now = options.now ?? new Date();
    const nowMillis = now.getTime();
    const result = { expiredAuthSessions: 0 };

    let afterSession: { readonly expiresAt: number; readonly sessionId: string } | undefined;
    const SessionCursor = Schema.Struct({ expiresAt: Schema.Number, sessionId: Schema.String });

    while (true) {
      const expiredBatch = yield* db.transaction((tx) =>
        Effect.gen(function* () {
          const rows = yield* tx
            .select({ expiresAt: s.authSessions.expiresAt, sessionId: s.authSessions.sessionId })
            .from(s.authSessions)
            .where(
              and(
                lt(s.authSessions.expiresAt, nowMillis),
                afterSession
                  ? or(
                      gt(s.authSessions.expiresAt, afterSession.expiresAt),
                      and(
                        eq(s.authSessions.expiresAt, afterSession.expiresAt),
                        gt(s.authSessions.sessionId, afterSession.sessionId),
                      ),
                    )
                  : undefined,
              ),
            )
            .orderBy(asc(s.authSessions.expiresAt), asc(s.authSessions.sessionId))
            .limit(MAINTENANCE_DELETE_BATCH_SIZE);

          if (rows.length === 0) return { deleted: 0, last: undefined, size: 0 };

          const candidates = rows.map((row) => Schema.decodeUnknownSync(SessionCursor)(row));
          const candidateIds = candidates.map((row) => row.sessionId);
          // Lock and re-check only the bounded candidate set: a refresh that
          // won the race keeps its row and descriptor.
          const expired = yield* tx
            .select({ sessionId: s.authSessions.sessionId })
            .from(s.authSessions)
            .where(
              and(
                inArray(s.authSessions.sessionId, candidateIds),
                lt(s.authSessions.expiresAt, nowMillis),
              ),
            )
            .for("update");
          const sessionIds = expired.map(
            (row) =>
              Schema.decodeUnknownSync(Schema.Struct({ sessionId: Schema.String }))(row).sessionId,
          );

          if (sessionIds.length === 0)
            return { deleted: 0, last: candidates.at(-1), size: candidates.length };

          // Descriptors have no foreign key to the library-owned session row,
          // so remove them in the same transaction as the sessions they name.
          yield* tx
            .delete(s.accountSessionContext)
            .where(inArray(s.accountSessionContext.sessionId, sessionIds));
          const deleted = yield* tx
            .delete(s.authSessions)
            .where(inArray(s.authSessions.sessionId, sessionIds));

          return {
            deleted: Number(deleted.affectedRows),
            last: candidates.at(-1),
            size: candidates.length,
          };
        }),
      );

      result.expiredAuthSessions += expiredBatch.deleted;
      if (expiredBatch.size < MAINTENANCE_DELETE_BATCH_SIZE) break;
      afterSession = expiredBatch.last;
    }

    return result;
  });
