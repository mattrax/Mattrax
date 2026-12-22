import { DatabaseSync } from "node:sqlite";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { Effect, Layer } from "effect";
import Stripe from "stripe";
import { Entropy, BurstLimit, KeyAudit, Mailer, ServicesConfig, Vendor, VendorTrust } from "./platform";
import { LinkStore } from "./link-store";
import { StripeClient } from "./stripe";
import { Database, VendorStore } from "./store";

/** A migrated in-memory SQLite database with the D1 surface the services use. */
export function migratedDatabase(): DatabaseSync {
  const db = new DatabaseSync(":memory:");
  db.exec("PRAGMA foreign_keys = ON");
  db.exec(readFileSync(fileURLToPath(new URL("../../migrations/0001_init.sql", import.meta.url)), "utf8"));
  return db;
}

export function sqliteD1(db: DatabaseSync): D1Database {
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
  const statement = (sql: string, values: unknown[] = []) => ({
    bind: (...args: unknown[]) => statement(sql, args),
    raw: unsupported,
    first: async <T>() => (db.prepare(sql).get(...(values as never[])) ?? null) as T | null,
    all: async <T>() => ({ results: db.prepare(sql).all(...(values as never[])) as T[], success: true, meta: meta(0, 0) }),
    run: async () => {
      const result = db.prepare(sql).run(...(values as never[]));
      return { success: true, results: [], meta: meta(Number(result.changes), Number(result.lastInsertRowid)) };
    },
  });
  return {
    prepare: (sql: string) => statement(sql),
    exec: unsupported,
    withSession: unsupported,
    dump: unsupported,
    batch: async (statements: { run: () => Promise<D1Result> }[]) => {
      db.exec("BEGIN");
      try {
        const results = [];
        for (const item of statements) results.push(await item.run());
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
  stripePriceCloudDevice: "price_cloud",
  stripePriceSelfHosted: "price_self",
  platformKeys: {},
};

export const testServices = (db: DatabaseSync) =>
  Layer.mergeAll(LinkStore.layer, VendorStore.layer).pipe(
    Layer.provideMerge(
      Layer.mergeAll(
        Layer.succeed(Database, sqliteD1(db)),
        Layer.succeed(ServicesConfig, testConfig),
        Layer.succeed(Entropy, {
          bytes: (length: number) => Uint8Array.from({ length }, () => (counter++ * 73 + 11) & 255),
        }),
        Layer.succeed(StripeClient, new Stripe("sk_test_unused")),
        Layer.succeed(Mailer, { send: () => Effect.succeed("message") }),
        Layer.succeed(BurstLimit, { allow: () => Effect.succeed(true) }),
        KeyAudit.layerNone,
        VendorTrust.layerApple,
        Vendor.layerGenerated,
      ),
    ),
  );
