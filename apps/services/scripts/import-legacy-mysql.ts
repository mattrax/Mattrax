import mysql, { type RowDataPacket } from "mysql2/promise";
import { Effect, Schema } from "effect";
import { databaseConfigFromUrl, mysqlConnectionOptions } from "@mattrax/cloud-services";

/**
 * Copy legacy billing rows from a pre-split application database into the
 * old MySQL services database. The hosted services schema now lives in D1; use
 * this only while cutting an installation over from the legacy Railway MySQL
 * deployment. D1 import is a manual `cf d1 execute` step in the rollout.
 *
 * Run this BEFORE applying the application migration that drops
 * `subscription`, `stripe_event` and `deployment_license`:
 *
 *   SOURCE_DATABASE_URL=mysql://… DATABASE_URL=mysql://… pnpm services db:import-legacy
 *
 * It is idempotent and only copies the rows billing still needs. Stripe event
 * history is intentionally not copied: the ledger only dedupes retries.
 */

/** A copy that failed, naming the table and row so the operator can act on it. */
class LegacyImportError extends Schema.TaggedError<LegacyImportError>()("LegacyImportError", {
  message: Schema.String,
}) {}

/** Each database gets a pool of this size so copies actually overlap. */
const IMPORT_CONCURRENCY = 4;

const sourceUrl = process.env.SOURCE_DATABASE_URL?.trim();
const targetUrl = process.env.DATABASE_URL?.trim();

if (!sourceUrl || !targetUrl) {
  console.error("SOURCE_DATABASE_URL and DATABASE_URL are required");
  process.exit(1);
}

const sourceConfig = databaseConfigFromUrl(sourceUrl);
const targetConfig = databaseConfigFromUrl(targetUrl);

const messageOf = (cause: unknown): string =>
  cause instanceof Error ? cause.message : String(cause);

const failure = (context: string, cause: unknown): LegacyImportError =>
  new LegacyImportError({ message: `${context}: ${messageOf(cause)}` });

type Pool = ReturnType<typeof mysql.createPool>;

const acquire = (config: typeof sourceConfig, label: string) =>
  Effect.tryPromise({
    try: async () => {
      const pool = mysql.createPool({
        ...mysqlConnectionOptions(config),
        multipleStatements: false,
        timezone: "Z",
        connectionLimit: IMPORT_CONCURRENCY,
        waitForConnections: true,
      });
      // createPool connects lazily; check the credentials now so a bad URL is
      // reported as a connection failure instead of the first table read.
      const connection = await pool.getConnection();
      connection.release();

      return pool;
    },
    catch: (cause) => failure(`Connecting to the ${label} database failed`, cause),
  });

const release = (pool: Pool) =>
  Effect.tryPromise({
    try: () => pool.end(),
    catch: (cause) => failure("Closing a database pool failed", cause),
  }).pipe(Effect.orDie);

/** Run one source read, naming the table and operation on failure. */
const read = <A>(
  table: string,
  operation: string,
  run: () => Promise<A>,
): Effect.Effect<A, LegacyImportError> =>
  Effect.tryPromise({
    try: run,
    catch: (cause) => failure(`${operation} ${table} failed`, cause),
  });

/** Copy every row, stopping on the first failure with its table and position. */
const copyRows = <Row>(
  table: string,
  rows: readonly Row[],
  insert: (row: Row) => Promise<unknown>,
): Effect.Effect<void, LegacyImportError> =>
  Effect.forEach(
    rows,
    (row, index) =>
      Effect.tryPromise({
        try: () => insert(row),
        catch: (cause) =>
          failure(`Writing ${table} row ${index + 1} of ${rows.length} failed`, cause),
      }).pipe(Effect.asVoid),
    { concurrency: IMPORT_CONCURRENCY, discard: true },
  );

const importRows = (source: Pool, target: Pool): Effect.Effect<void, LegacyImportError> =>
  Effect.gen(function* () {
    const hasTable = (name: string): Effect.Effect<boolean, LegacyImportError> =>
      read(name, "Checking whether the source table", async () => {
        const [rows] = await source.query<Array<RowDataPacket & { n: number }>>(
          "SELECT COUNT(*) AS n FROM information_schema.tables WHERE table_schema = DATABASE() AND table_name = ?",
          [name],
        );

        return Number(rows[0]?.n ?? 0) > 0;
      });

    if (yield* hasTable("deployment_license")) {
      const rows = yield* read("deployment_license", "Reading", () =>
        source.query<Array<RowDataPacket & Record<string, unknown>>>(
          "SELECT * FROM deployment_license",
        ),
      ).pipe(Effect.map(([rows]) => rows));

      yield* copyRows("deployment_license", rows, (row) =>
        target.query(
          `INSERT INTO services_deployment_license
            (id, name, license_key_hash, license_key_prefix, origin, contact_email,
             stripe_customer_id, stripe_subscription_id, plan, status, device_count,
             tenant_count, period_end, cancel_at_period_end, last_seen_at, created_at, updated_at)
           VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
           ON DUPLICATE KEY UPDATE
             name = VALUES(name), origin = VALUES(origin), contact_email = VALUES(contact_email),
             stripe_customer_id = VALUES(stripe_customer_id),
             stripe_subscription_id = VALUES(stripe_subscription_id), plan = VALUES(plan),
             status = VALUES(status), device_count = VALUES(device_count),
             tenant_count = VALUES(tenant_count), period_end = VALUES(period_end),
             cancel_at_period_end = VALUES(cancel_at_period_end),
             last_seen_at = VALUES(last_seen_at), updated_at = VALUES(updated_at)`,
          [
            row.id,
            row.name,
            row.license_key_hash,
            row.license_key_prefix,
            row.origin,
            row.contact_email,
            row.stripe_customer_id,
            row.stripe_subscription_id,
            row.plan ?? "device",
            row.status,
            row.device_count ?? 0,
            row.tenant_count ?? 0,
            row.period_end,
            row.cancel_at_period_end ?? false,
            row.last_seen_at,
            row.created_at,
            row.updated_at,
          ],
        ),
      );

      console.log(`Copied ${rows.length} deployment licences.`);
    }

    if (yield* hasTable("organization")) {
      const rows = yield* read("organization", "Reading", () =>
        source.query<Array<RowDataPacket & Record<string, unknown>>>(
          "SELECT id, name, stripe_customer_id, created_at, updated_at FROM organization WHERE stripe_customer_id IS NOT NULL",
        ),
      ).pipe(Effect.map(([rows]) => rows));

      yield* copyRows("organization", rows, (row) =>
        target.query(
          `INSERT INTO services_tenant
             (id, name, stripe_customer_id, created_at, updated_at)
           VALUES (?, ?, ?, ?, ?)
           ON DUPLICATE KEY UPDATE name = VALUES(name),
             stripe_customer_id = VALUES(stripe_customer_id), updated_at = VALUES(updated_at)`,
          [row.id, row.name, row.stripe_customer_id, row.created_at, row.updated_at],
        ),
      );

      console.log(`Copied ${rows.length} hosted tenants.`);
    }

    if (yield* hasTable("subscription")) {
      const rows = yield* read("subscription", "Reading", () =>
        source.query<Array<RowDataPacket & Record<string, unknown>>>("SELECT * FROM subscription"),
      ).pipe(Effect.map(([rows]) => rows));

      yield* copyRows("subscription", rows, (row) =>
        target.query(
          `INSERT INTO services_subscription
             (id, plan, tenant_id, stripe_customer_id, stripe_subscription_id, status,
              period_start, period_end, cancel_at_period_end, created_at, updated_at)
           VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
           ON DUPLICATE KEY UPDATE plan = VALUES(plan), tenant_id = VALUES(tenant_id),
             stripe_customer_id = VALUES(stripe_customer_id),
             stripe_subscription_id = VALUES(stripe_subscription_id), status = VALUES(status),
             period_start = VALUES(period_start), period_end = VALUES(period_end),
             cancel_at_period_end = VALUES(cancel_at_period_end),
             updated_at = VALUES(updated_at)`,
          [
            row.id,
            row.plan,
            row.reference_id,
            row.stripe_customer_id,
            row.stripe_subscription_id,
            row.status,
            row.period_start,
            row.period_end,
            row.cancel_at_period_end,
            row.created_at,
            row.updated_at,
          ],
        ),
      );

      console.log(`Copied ${rows.length} hosted subscriptions.`);
    }
  });

await Effect.runPromise(
  Effect.acquireUseRelease(
    acquire(sourceConfig, "source"),
    (source) =>
      Effect.acquireUseRelease(
        acquire(targetConfig, "target"),
        (target) => importRows(source, target),
        release,
      ),
    release,
  ),
).catch((error: unknown) => {
  console.error(error instanceof Error ? error.message : error);
  process.exitCode = 1;
});
