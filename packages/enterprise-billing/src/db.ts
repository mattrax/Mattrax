import { Cause, Context, Data, Effect, Exit, Layer } from "effect";
import type { Effect as EffectType } from "effect";
import * as D1Drizzle from "drizzle-orm/effect-d1";
import type { QueryEffectHKTBase } from "drizzle-orm/effect-core/query-effect";
import type { SQLiteEffectDatabase } from "drizzle-orm/sqlite-core/effect/db";
import { layer as d1Layer } from "@effect/sql-d1/D1Client";
import type { D1Database } from "@cloudflare/workers-types";

type ServicesDbHKT = QueryEffectHKTBase & { readonly context: never };

export type ServicesDbRaw = SQLiteEffectDatabase<ServicesDbHKT, unknown>;

/**
 * Drizzle handle for the isolated `services_` schema.
 *
 * The dialect is the SQLite Effect shape rather than the concrete D1 class:
 * the Worker provides D1, while tests and the reconciliation tooling can
 * provide a Node SQLite database or an in-memory fake with the same query
 * surface.
 */
export type ServicesDb = Pick<ServicesDbRaw, "select" | "insert" | "update" | "delete"> & {
  readonly transaction: <A, E, R>(
    work: (tx: ServicesDb) => EffectType.Effect<A, E, R>,
  ) => EffectType.Effect<A, unknown, R>;
};

/**
 * A Stripe event id already claimed by another delivery. D1 rejects
 * `BEGIN`/`COMMIT`; the transaction boundary is a single atomic `batch()`,
 * and the ledger's primary key aborts that batch when two deliveries race.
 */
export class DuplicateServicesEvent extends Data.TaggedError("DuplicateServicesEvent")<
  Record<never, never>
> {}

type CompiledQuery = { readonly sql: string; readonly params: ReadonlyArray<unknown> };

/**
 * Only the builder operations the billing code uses. Keeping this narrow makes
 * the adapter auditable: a new operation must be deliberately supported before
 * it can enter a batch.
 */
type WriteBuilder = {
  values(value: unknown): WriteBuilder;
  set(value: unknown): WriteBuilder;
  where(condition: unknown): WriteBuilder;
  onConflictDoNothing(config: unknown): WriteBuilder;
  onConflictDoUpdate(config: unknown): WriteBuilder;
  returning(fields?: unknown): WriteBuilder;
  prepare(): { getQuery(): CompiledQuery };
};

const errorText = (cause: unknown, seen = new Set<unknown>()): string => {
  if (typeof cause === "string") return cause;
  if (cause === null || typeof cause !== "object" || seen.has(cause)) return "";
  seen.add(cause);

  if (Cause.isCause(cause))
    return cause.reasons
      .map((reason) => {
        if (Cause.isFailReason(reason)) return errorText(reason.error, seen);
        if (Cause.isDieReason(reason)) return errorText(reason.defect, seen);

        return "";
      })
      .join(" ");

  if (cause instanceof DuplicateServicesEvent) return "DuplicateServicesEvent";

  const message = cause instanceof Error ? cause.message : "";
  const nested = "cause" in cause ? errorText(cause.cause, seen) : "";

  return `${message} ${nested}`;
};

export const isDuplicateServicesEventFailure = (cause: unknown): boolean => {
  const message = errorText(cause);

  if (message.includes("DuplicateServicesEvent")) return true;

  return (
    message.includes("services_stripe_event") &&
    /unique constraint failed|constraint unique|duplicate entry|already exists/i.test(message)
  );
};

/**
 * Queue one write instead of executing it. The callback sees a plausible
 * result so its control flow continues; D1 applies every queued statement in
 * one batch at the end, and any failure (including the ledger primary key)
 * rolls the whole batch back.
 */
const lazyWrite = (builder: unknown, queue: CompiledQuery[], state: { returnsRows: boolean }) => {
  let current = builder as WriteBuilder;

  const chain: WriteBuilder & Iterable<EffectType.Effect<unknown>> = {
    values(value) {
      current = current.values(value);

      return chain;
    },
    set(value) {
      current = current.set(value);

      return chain;
    },
    where(condition) {
      current = current.where(condition);

      return chain;
    },
    onConflictDoNothing(config) {
      current = current.onConflictDoNothing(config);

      return chain;
    },
    onConflictDoUpdate(config) {
      current = current.onConflictDoUpdate(config);

      return chain;
    },
    returning(fields) {
      current = current.returning(fields);
      state.returnsRows = true;

      return chain;
    },
    prepare() {
      return current.prepare();
    },
    [Symbol.iterator]() {
      return Effect.sync(() => {
        queue.push(current.prepare().getQuery());

        return state.returnsRows ? [{}] : { meta: { changes: 1 } };
      })[Symbol.iterator]();
    },
  };

  return chain;
};

/**
 * D1 has no interactive transactions: `BEGIN`/`COMMIT` are rejected, and
 * `batch()` is the atomic unit. Collect writes from the callback, execute
 * them in one batch, and let the ledger's primary key abort a duplicate
 * delivery. Reads run normally before the batch.
 */
const withTransactions = (db: ServicesDbRaw, database: D1Database): ServicesDb => {
  const transaction = <A, E, R>(
    work: (tx: ServicesDb) => EffectType.Effect<A, E, R>,
  ): EffectType.Effect<A, unknown, R> =>
    Effect.gen(function* () {
      const queue: CompiledQuery[] = [];

      const insert = (table: Parameters<ServicesDb["insert"]>[0]) =>
        lazyWrite(db.insert(table), queue, { returnsRows: false });

      const update = (table: Parameters<ServicesDb["update"]>[0]) =>
        lazyWrite(db.update(table), queue, { returnsRows: false });

      const remove = (table: Parameters<ServicesDb["delete"]>[0]) =>
        lazyWrite(db.delete(table), queue, { returnsRows: false });

      const tx = {
        select: db.select.bind(db),
        // oxlint-disable-next-line quality/no-chained-type-assertions -- The lazy adapter implements the builder chain the billing code uses; the cast keeps the public ServicesDb contract unchanged.
        insert: insert as unknown as ServicesDb["insert"],
        // oxlint-disable-next-line quality/no-chained-type-assertions -- Same deliberate adapter boundary as insert.
        update: update as unknown as ServicesDb["update"],
        // oxlint-disable-next-line quality/no-chained-type-assertions -- Same deliberate adapter boundary as insert.
        delete: remove as unknown as ServicesDb["delete"],
        transaction,
      } satisfies ServicesDb;

      const result = yield* Effect.exit(work(tx));

      if (Exit.isFailure(result)) return yield* Effect.failCause(result.cause);

      if (queue.length > 0)
        yield* Effect.tryPromise({
          try: () =>
            database.batch(
              queue.map((statement) => database.prepare(statement.sql).bind(...statement.params)),
            ),
          catch: (cause) =>
            isDuplicateServicesEventFailure(cause) ? new DuplicateServicesEvent() : cause,
        });

      return result.value;
    });

  return {
    select: db.select.bind(db),
    insert: db.insert.bind(db),
    update: db.update.bind(db),
    delete: db.delete.bind(db),
    transaction,
  };
};

/** Wrap a SQLite Effect database with the services transaction shape. */
export const servicesDbFromRaw = (db: ServicesDbRaw): ServicesDb => ({
  select: db.select.bind(db),
  insert: db.insert.bind(db),
  update: db.update.bind(db),
  delete: db.delete.bind(db),
  transaction: (work) => db.transaction((tx) => work(tx)),
});

export class Db extends Context.Service<Db, ServicesDb>()("mattrax/ServicesDb") {
  /** Build the billing handle for one Worker request from its D1 binding. */
  static readonly layerFromD1 = (database: D1Database) =>
    Layer.effect(
      Db,
      Effect.map(D1Drizzle.makeWithDefaults({}), (db) => withTransactions(db, database)),
    ).pipe(Layer.provide(d1Layer({ db: database })), Layer.orDie);
}
