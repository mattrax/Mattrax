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

const statements = [
  `CREATE TABLE services_deployment_license (
    id text PRIMARY KEY,
    name text NOT NULL,
    license_key_hash text NOT NULL,
    license_key_prefix text NOT NULL,
    origin text,
    contact_email text,
    stripe_customer_id text,
    stripe_subscription_id text,
    plan text DEFAULT 'device' NOT NULL,
    status text,
    device_count integer DEFAULT 0 NOT NULL,
    tenant_count integer DEFAULT 0 NOT NULL,
    period_end integer,
    cancel_at_period_end integer DEFAULT false NOT NULL,
    last_seen_at integer,
    created_at integer NOT NULL,
    updated_at integer NOT NULL
  )`,
  `CREATE TABLE services_stripe_event (
    id text PRIMARY KEY,
    type text NOT NULL,
    tenant_id text,
    license_id text,
    received_at integer NOT NULL
  )`,
  `CREATE TABLE services_subscription (
    id text PRIMARY KEY,
    plan text NOT NULL,
    tenant_id text NOT NULL,
    stripe_customer_id text,
    stripe_subscription_id text,
    status text NOT NULL,
    entitlement_revision integer DEFAULT 0 NOT NULL,
    period_start integer,
    period_end integer,
    cancel_at_period_end integer,
    created_at integer NOT NULL,
    updated_at integer NOT NULL
  )`,
  `CREATE TABLE services_tenant (
    id text PRIMARY KEY,
    name text NOT NULL,
    stripe_customer_id text,
    entitlement_synced_at integer,
    created_at integer NOT NULL,
    updated_at integer NOT NULL
  )`,
  `CREATE TABLE services_tenant_usage (
    tenant_id text PRIMARY KEY,
    billable_devices integer DEFAULT 0 NOT NULL,
    devices_used integer DEFAULT 0 NOT NULL,
    tenant_count integer DEFAULT 0 NOT NULL,
    reported_at integer NOT NULL
  )`,
  "CREATE UNIQUE INDEX services_deployment_license_key_unique ON services_deployment_license (license_key_hash)",
  "CREATE UNIQUE INDEX services_deployment_license_customer_unique ON services_deployment_license (stripe_customer_id)",
  "CREATE INDEX services_stripe_event_received_at_idx ON services_stripe_event (received_at)",
  "CREATE UNIQUE INDEX services_subscription_tenant_unique ON services_subscription (tenant_id)",
  "CREATE UNIQUE INDEX services_subscription_stripe_unique ON services_subscription (stripe_subscription_id)",
  "CREATE UNIQUE INDEX services_tenant_customer_unique ON services_tenant (stripe_customer_id)",
] as const;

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
  const databaseLayer = Layer.effect(
    Db,
    Effect.map(TestDatabase, servicesDbFromRaw),
  ).pipe(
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
