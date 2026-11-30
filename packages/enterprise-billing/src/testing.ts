import { readFileSync, readdirSync } from "node:fs";
import { Context, Effect, Layer, ManagedRuntime } from "effect";
import { sql } from "drizzle-orm";
import type { SQLWrapper } from "drizzle-orm";
import * as SqliteDrizzle from "drizzle-orm/effect-sqlite-node";
import { layer as sqliteLayer } from "@effect/sql-sqlite-node/SqliteClient";
import { Db, servicesDbFromRaw } from "./db.ts";
import type { ServicesDb, ServicesDbRaw } from "./db.ts";

/**
 * A real SQLite database with the D1 services schema, for tests and tooling.
 *
 * The Worker uses D1; the same schema, Drizzle queries, conflict clauses and
 * transaction semantics run here through Node's built-in `node:sqlite`. Tests
 * that need production-shaped constraint behaviour use this instead of the
 * in-memory fake store.
 */

const migrationsDirectory = new URL("../../../apps/services/migrations/", import.meta.url);

const statements = readdirSync(migrationsDirectory, { withFileTypes: true })
  .filter((entry) => entry.isDirectory())
  .sort((left, right) => left.name.localeCompare(right.name))
  .flatMap((entry) =>
    readFileSync(new URL(`${entry.name}/migration.sql`, migrationsDirectory), "utf8")
      .split("--> statement-breakpoint")
      .map((statement) => statement.trim())
      .filter(Boolean),
  );

export const servicesMigrationStatements: ReadonlyArray<string> = statements;

export type ServicesTestDatabase = {
  readonly db: ServicesDb;
  readonly all: <Row extends Record<string, unknown>>(query: SQLWrapper) => Promise<Row[]>;
  readonly get: <Row extends Record<string, unknown>>(
    query: SQLWrapper,
  ) => Promise<Row | undefined>;
  readonly run: (query: SQLWrapper) => Promise<void>;
  /** Empty every services table between tests. */
  readonly clear: () => Promise<void>;
  readonly dispose: () => Promise<void>;
};

export const makeServicesTestDatabase = async (): Promise<ServicesTestDatabase> => {
  class TestDatabase extends Context.Service<TestDatabase, ServicesDbRaw>()("TestDatabase") {}

  const testDatabaseLayer = Layer.effect(TestDatabase, SqliteDrizzle.makeWithDefaults());
  const databaseLayer = Layer.effect(Db, Effect.map(TestDatabase, servicesDbFromRaw)).pipe(
    Layer.provideMerge(testDatabaseLayer),
    Layer.provide(sqliteLayer({ filename: ":memory:" })),
    Layer.orDie,
  );
  const runtime = ManagedRuntime.make(databaseLayer);

  const database = await runtime.runPromise(TestDatabase);
  const db = await runtime.runPromise(Db);

  for (const statement of statements) await runtime.runPromise(database.run(sql.raw(statement)));

  return {
    db,
    all: (query) => runtime.runPromise(database.all(query)),
    get: (query) => runtime.runPromise(database.get(query)),
    run: async (query) => {
      await runtime.runPromise(database.run(query));
    },
    clear: async () => {
      for (const table of [
        "services_deployment_identity",
        "services_apns_identity_rate_limit",
        "services_apns_identity_request",
        "services_apns_identity_approval",
        "services_stripe_event",
        "services_subscription",
        "services_tenant_usage",
        "services_tenant",
        "services_deployment_license",
      ])
        await runtime.runPromise(database.run(sql.raw(`DELETE FROM ${table}`)));
    },
    dispose: () => runtime.dispose(),
  };
};
