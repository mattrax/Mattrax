import mysql from "mysql2/promise";
import type { RowDataPacket } from "mysql2/promise";
import { d1Batch, d1HttpConfigFromEnv, D1HttpError } from "@mattrax/cloud-services/d1-http";
import type { D1Scalar } from "@mattrax/cloud-services/d1-http";

/**
 * Copy the legacy services tables from MySQL into the Worker's D1 database.
 *
 * Run before pointing billing at the Worker:
 *
 *   SOURCE_DATABASE_URL=mysql://… \
 *   CLOUDFLARE_ACCOUNT_ID=… CLOUDFLARE_API_TOKEN=… MATTRAX_SERVICES_D1_ID=… \
 *     pnpm --filter @mattrax/services db:import-legacy
 *
 * Dates become Unix milliseconds in UTC, booleans become 0/1, and every table
 * is upserted by primary key so the import can be re-run after a Stripe webhook
 * has already written newer rows.
 */

type SourceRow = Record<string, unknown>;

type TablePlan = {
  readonly name: string;
  readonly sourceNames: ReadonlyArray<string>;
  readonly target: string;
  readonly primaryKey: ReadonlyArray<string>;
  readonly columns: ReadonlyArray<string>;
  readonly select?: string;
  readonly map: (row: SourceRow) => ReadonlyArray<D1Scalar>;
};

const sourceUrl = process.env.SOURCE_DATABASE_URL?.trim();
const d1 = d1HttpConfigFromEnv();

if (!sourceUrl || !d1) {
  console.error(
    "SOURCE_DATABASE_URL and CLOUDFLARE_ACCOUNT_ID/CLOUDFLARE_API_TOKEN/MATTRAX_SERVICES_D1_ID are required",
  );
  process.exit(1);
}

const stringOf = (value: unknown): string | null =>
  value === null || value === undefined ? null : String(value);

const millis = (value: unknown): number | null => {
  if (value === null || value === undefined) return null;
  if (value instanceof Date) return value.getTime();
  if (typeof value === "number") return value < 100_000_000_000 ? value * 1_000 : value;
  if (typeof value === "string") {
    const parsed = Date.parse(value.includes("T") || value.endsWith("Z") ? value : `${value}Z`);

    return Number.isNaN(parsed) ? null : parsed;
  }

  return null;
};

const intOf = (value: unknown): number => {
  const parsed = typeof value === "number" ? value : Number(value);

  return Number.isFinite(parsed) ? Math.trunc(parsed) : 0;
};

const boolOf = (value: unknown): number => (value === true || value === 1 || value === "1" ? 1 : 0);

const tables: ReadonlyArray<TablePlan> = [
  {
    name: "deployment licenses",
    sourceNames: ["deployment_license", "services_deployment_license"],
    target: "services_deployment_license",
    primaryKey: ["id"],
    columns: [
      "id",
      "name",
      "license_key_hash",
      "license_key_prefix",
      "origin",
      "contact_email",
      "stripe_customer_id",
      "stripe_subscription_id",
      "plan",
      "status",
      "device_count",
      "tenant_count",
      "period_end",
      "cancel_at_period_end",
      "last_seen_at",
      "created_at",
      "updated_at",
    ],
    map: (row) => [
      stringOf(row.id),
      stringOf(row.name) ?? stringOf(row.id) ?? "Deployment",
      stringOf(row.license_key_hash) ?? "",
      stringOf(row.license_key_prefix) ?? "",
      stringOf(row.origin),
      stringOf(row.contact_email),
      stringOf(row.stripe_customer_id),
      stringOf(row.stripe_subscription_id),
      stringOf(row.plan) ?? "device",
      stringOf(row.status),
      intOf(row.device_count),
      intOf(row.tenant_count),
      millis(row.period_end),
      boolOf(row.cancel_at_period_end),
      millis(row.last_seen_at),
      millis(row.created_at) ?? Date.now(),
      millis(row.updated_at) ?? Date.now(),
    ],
  },
  {
    name: "hosted tenants",
    sourceNames: ["organization", "services_tenant"],
    target: "services_tenant",
    primaryKey: ["id"],
    columns: [
      "id",
      "name",
      "stripe_customer_id",
      "entitlement_synced_at",
      "created_at",
      "updated_at",
    ],
    select: "* FROM organization WHERE stripe_customer_id IS NOT NULL",
    map: (row) => [
      stringOf(row.id),
      stringOf(row.name) ?? stringOf(row.id) ?? "Tenant",
      stringOf(row.stripe_customer_id),
      millis(row.entitlement_synced_at),
      millis(row.created_at) ?? Date.now(),
      millis(row.updated_at) ?? Date.now(),
    ],
  },
  {
    name: "hosted subscriptions",
    sourceNames: ["subscription", "services_subscription"],
    target: "services_subscription",
    primaryKey: ["id"],
    columns: [
      "id",
      "plan",
      "tenant_id",
      "stripe_customer_id",
      "stripe_subscription_id",
      "status",
      "entitlement_revision",
      "period_start",
      "period_end",
      "cancel_at_period_end",
      "created_at",
      "updated_at",
    ],
    map: (row) => [
      stringOf(row.id),
      stringOf(row.plan) ?? "device",
      stringOf(row.tenant_id ?? row.reference_id),
      stringOf(row.stripe_customer_id),
      stringOf(row.stripe_subscription_id),
      stringOf(row.status) ?? "incomplete",
      intOf(row.entitlement_revision),
      millis(row.period_start),
      millis(row.period_end),
      boolOf(row.cancel_at_period_end),
      millis(row.created_at) ?? Date.now(),
      millis(row.updated_at) ?? Date.now(),
    ],
  },
  {
    name: "tenant usage",
    sourceNames: ["services_tenant_usage"],
    target: "services_tenant_usage",
    primaryKey: ["tenant_id"],
    columns: ["tenant_id", "billable_devices", "devices_used", "tenant_count", "reported_at"],
    map: (row) => [
      stringOf(row.tenant_id),
      intOf(row.billable_devices),
      intOf(row.devices_used),
      intOf(row.tenant_count),
      millis(row.reported_at),
    ],
  },
  {
    name: "stripe events",
    sourceNames: ["services_stripe_event"],
    target: "services_stripe_event",
    primaryKey: ["id"],
    columns: ["id", "type", "tenant_id", "license_id", "received_at"],
    map: (row) => [
      stringOf(row.id),
      stringOf(row.type),
      stringOf(row.tenant_id),
      stringOf(row.license_id),
      millis(row.received_at),
    ],
  },
];

const quote = (name: string) => `"${name.replaceAll('"', '""')}"`;

const upsert = (table: TablePlan) => {
  const columns = table.columns.map(quote).join(", ");
  const placeholders = table.columns.map(() => "?").join(", ");
  const updates = table.columns
    .filter((column) => !table.primaryKey.includes(column))
    .map((column) => `${quote(column)} = excluded.${quote(column)}`)
    .join(", ");

  return `INSERT INTO ${quote(table.target)} (${columns}) VALUES (${placeholders})
    ON CONFLICT (${table.primaryKey.map(quote).join(", ")}) DO UPDATE SET ${updates}`;
};

const connection = await mysql.createConnection({ uri: sourceUrl, timezone: "Z" });

try {
  const hasTable = async (name: string): Promise<boolean> => {
    const [rows] = await connection.query<Array<RowDataPacket & { n: number }>>(
      "SELECT COUNT(*) AS n FROM information_schema.tables WHERE table_schema = DATABASE() AND table_name = ?",
      [name],
    );

    return Number(rows[0]?.n ?? 0) > 0;
  };

  for (const table of tables) {
    let sourceName: string | undefined;

    for (const candidate of table.sourceNames)
      if (await hasTable(candidate)) {
        sourceName = candidate;

        break;
      }

    if (!sourceName) {
      console.log(`Skipping ${table.name}: no source table.`);

      continue;
    }

    const select = table.select ?? `* FROM ${sourceName}`;
    const [rows] = await connection.query<Array<RowDataPacket>>(`SELECT ${select}`);

    if (rows.length === 0) {
      console.log(`Skipping ${table.name}: no rows.`);

      continue;
    }

    const sql = upsert(table);
    const statements = rows.map((row) => ({
      sql,
      params: table.map(row),
    }));

    for (let index = 0; index < statements.length; index += 100)
      await d1Batch(d1, statements.slice(index, index + 100));

    console.log(`Copied ${rows.length} ${table.name} to D1.`);
  }
} catch (error) {
  if (error instanceof D1HttpError) console.error(error.message);
  else console.error(error instanceof Error ? error.message : error);

  process.exitCode = 1;
} finally {
  await connection.end();
}
