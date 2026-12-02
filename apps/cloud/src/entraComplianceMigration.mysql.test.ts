import { readdirSync, readFileSync } from "node:fs";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { startMysqlFixture } from "../../../packages/enterprise-backend/tests/mysql.js";
import type { MysqlFixture } from "../../../packages/enterprise-backend/tests/mysql.js";

/**
 * Replay every migration against an empty MySQL database, then compare the
 * result with the latest snapshot. Drizzle's "no schema changes" check only
 * compares snapshots, so a join migration with a no-op SQL body (or a column
 * added to a snapshot without DDL) passes `db:generate` while a real deploy
 * fails with "Unknown column". This test closes that gap.
 */
const enabled = Boolean(process.env.TEST_MYSQL_URL?.trim());

const migrationsRoot = new URL("../migrations/", import.meta.url);

type SnapshotEntry = {
  readonly name?: string;
  readonly table?: string;
  readonly entityType: "tables" | "columns" | "indexes" | "pks" | "fks";
};

const migrationDirectories = () =>
  readdirSync(migrationsRoot, { withFileTypes: true })
    .filter((entry) => entry.isDirectory())
    .map((entry) => entry.name)
    .sort();

const statements = (sql: string) =>
  sql
    .split("--> statement-breakpoint")
    .map((statement) => statement.trim())
    .filter((statement) => statement.length > 0 && !/^--[^\n]*$/.test(statement));

describe.skipIf(!enabled)("entra compliance migration replay", () => {
  let fixture: MysqlFixture;
  const applied: string[] = [];

  beforeAll(async () => {
    const started = await startMysqlFixture({ bootstrap: false });

    if (!started) throw new Error("TEST_MYSQL_URL did not start a fixture");

    fixture = started;

    for (const directory of migrationDirectories()) {
      const path = new URL(`${directory}/migration.sql`, migrationsRoot);

      let sql: string;

      try {
        sql = readFileSync(path, "utf8");
      } catch {
        continue;
      }

      for (const statement of statements(sql)) await fixture.query(statement);

      applied.push(directory);
    }
  }, 180_000);

  afterAll(async () => {
    await fixture?.dispose();
  });

  it("applies every migration in order", () => {
    expect(applied.length).toBeGreaterThan(0);
    expect(applied.at(-1)).toMatch(/^2026/);
  });

  it("the latest snapshot's tables and columns all exist after replay", async () => {
    const latest = applied.at(-1)!;
    const snapshot = JSON.parse(
      readFileSync(new URL(`${latest}/snapshot.json`, migrationsRoot), "utf8"),
    ) as { ddl: ReadonlyArray<SnapshotEntry> };
    const expectedTables = new Set(
      snapshot.ddl.filter((entry) => entry.entityType === "tables").map((entry) => entry.name),
    );
    const expectedColumns = snapshot.ddl
      .filter((entry) => entry.entityType === "columns")
      .map((entry) => ({ table: entry.table, column: entry.name }));

    const rows = (await fixture.query(
      `SELECT TABLE_NAME, COLUMN_NAME FROM information_schema.columns WHERE TABLE_SCHEMA = ?`,
      [fixture.database],
    )) as Array<{ TABLE_NAME: string; COLUMN_NAME: string }>;
    const actualTables = new Set(rows.map((row) => row.TABLE_NAME));
    const actualColumns = new Set(rows.map((row) => `${row.TABLE_NAME}.${row.COLUMN_NAME}`));

    const missingTables = [...expectedTables].filter((table) => !actualTables.has(table!));
    const missingColumns = expectedColumns
      .map((column) => `${column.table}.${column.column}`)
      .filter((column) => !actualColumns.has(column));

    expect(missingTables).toEqual([]);
    expect(missingColumns).toEqual([]);
  });

  it("has the columns the Entra compliance code queries", async () => {
    const rows = (await fixture.query(
      `SELECT TABLE_NAME, COLUMN_NAME FROM information_schema.columns WHERE TABLE_SCHEMA = ?`,
      [fixture.database],
    )) as Array<{ TABLE_NAME: string; COLUMN_NAME: string }>;
    const columns = new Set(rows.map((row) => `${row.TABLE_NAME}.${row.COLUMN_NAME}`));

    expect([...columns]).toEqual(
      expect.arrayContaining([
        "entra_compliance_config.rules",
        "entra_compliance_config.windows_graph_acknowledged",
        "entra_compliance_device.rule_non_compliant_since",
        "entra_compliance_device.last_graph_state",
        "entra_compliance_device.last_webhook_state",
      ]),
    );
  });
});
