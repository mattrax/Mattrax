import { DatabaseSync } from "node:sqlite";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { Effect, Layer } from "effect";
import Stripe from "stripe";
import { Entropy, BurstLimit, KeyAudit, Mailer, OriginProbe, ServicesConfig, Vendor, VendorTrust } from "./platform";
import { Connections } from "./connections";
import { TenantStore } from "./tenant-store";
import { StripeClient } from "./stripe";
import { Database, VendorStore } from "./store";

/** A migrated in-memory SQLite database with the D1 surface the services use. */
export function migratedDatabase(): DatabaseSync {
  const db = new DatabaseSync(":memory:");
  db.exec("PRAGMA foreign_keys = ON");
  db.exec(readFileSync(fileURLToPath(new URL("../../migrations/0001_init.sql", import.meta.url)), "utf8"));
  return db;
}

/**
 * The D1 surface over SQLite. Every call first awaits `roundTrip`, which
 * stands in for the network: a test that yields there lets concurrent requests
 * run between each other's statements. A batch runs as one transaction.
 */
export function sqliteD1(db: DatabaseSync, options: { readonly roundTrip?: () => Promise<void> } = {}): D1Database {
  const roundTrip = options.roundTrip ?? (() => Promise.resolve());
  const unsupported = () => {
    throw new Error("Not supported by the test database.");
  };
  const meta = (changes: number, lastRowId: number): D1Result["meta"] => ({
    duration: 0,
    size_after: 0,
    rows_read: 0,
    rows_written: changes,
    last_row_id: lastRowId,
    changed_db: changes > 0,
    changes,
  });
  interface Statement {
    readonly bind: (...args: unknown[]) => Statement;
    readonly raw: () => never;
    readonly first: <T>() => Promise<T | null>;
    readonly all: <T>() => Promise<D1Result<T>>;
    readonly run: () => Promise<D1Result>;
    readonly execute: () => D1Result;
  }
  const statement = (sql: string, values: unknown[] = []): Statement => {
    const execute = (): D1Result => {
      const result = db.prepare(sql).run(...(values as never[]));
      return { success: true, results: [], meta: meta(Number(result.changes), Number(result.lastInsertRowid)) };
    };
    return {
      bind: (...args: unknown[]) => statement(sql, args),
      raw: unsupported,
      first: async <T>() => {
        await roundTrip();
        return (db.prepare(sql).get(...(values as never[])) ?? null) as T | null;
      },
      all: async <T>() => {
        await roundTrip();
        return { results: db.prepare(sql).all(...(values as never[])) as T[], success: true as const, meta: meta(0, 0) };
      },
      run: async () => {
        await roundTrip();
        return execute();
      },
      execute,
    };
  };
  return {
    prepare: (sql: string) => statement(sql),
    exec: unsupported,
    withSession: unsupported,
    dump: unsupported,
    batch: async (statements: Statement[]) => {
      await roundTrip();
      db.exec("BEGIN");
      try {
        const results = [];
        for (const item of statements) results.push(item.execute());
        db.exec("COMMIT");
        return results;
      } catch (error) {
        db.exec("ROLLBACK");
        throw error;
      }
    },
  } as D1Database;
}

let counter = 0;

export const testConfig = {
  publicUrl: "https://mattrax.app",
  appleTeamId: "TEAM123456",
  operatorEmail: "ops@mattrax.app",
  vendorKeyArn: "in-memory",
  hostedServerKeys: [] as readonly string[],
  stripeWebhookSecret: "whsec_test",
};

export const notConnected = Connections.layer(() => ({ request: async () => ({ error: { code: "not_connected", message: "The server is not connected." } }) }));

export const testServices = (
  db: DatabaseSync,
  options: {
    readonly hostedServerKeys?: readonly string[];
    readonly connections?: Layer.Layer<Connections>;
    readonly stripe?: Stripe;
    readonly probe?: (origin: string) => string | null;
    readonly burst?: (key: string) => boolean;
    readonly roundTrip?: () => Promise<void>;
  } = {},
) =>
  Layer.mergeAll(TenantStore.layer, VendorStore.layer).pipe(
    Layer.provideMerge(
      Layer.mergeAll(
        Layer.succeed(Database, sqliteD1(db, options.roundTrip === undefined ? {} : { roundTrip: options.roundTrip })),
        Layer.succeed(ServicesConfig, { ...testConfig, hostedServerKeys: options.hostedServerKeys ?? [] }),
        options.connections ?? notConnected,
        Layer.succeed(Entropy, {
          bytes: (length: number) => Uint8Array.from({ length }, () => (counter++ * 73 + 11) & 255),
        }),
        Layer.succeed(StripeClient, options.stripe ?? new Stripe("sk_test_unused")),
        Layer.succeed(Mailer, { send: () => Effect.succeed("message") }),
        Layer.succeed(BurstLimit, { allow: (key: string) => Effect.sync(() => options.burst?.(key) ?? true) }),
        Layer.succeed(OriginProbe, { keyIdAt: (origin: string) => Effect.sync(() => options.probe?.(origin) ?? null) }),
        KeyAudit.layerNone,
        VendorTrust.layerApple,
        Vendor.layerGenerated,
      ),
    ),
  );
