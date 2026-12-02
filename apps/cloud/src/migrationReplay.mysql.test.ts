import { readFileSync, readdirSync } from "node:fs";
import { join } from "node:path";
import mysql from "mysql2/promise";
import type { RowDataPacket } from "mysql2/promise";
import { afterAll, beforeAll, describe, expect, it } from "vitest";

/**
 * Opt-in MySQL migration replay.
 *
 * The SQL path is materially different from the schema snapshot: drizzle can
 * emit a column drop/add while forgetting to recreate a named index. This test
 * applies every migration in order, then repeats from the state before the
 * seat-release migration with two existing seats and checks the final index.
 */
const enabled = Boolean(process.env.TEST_MYSQL_URL?.trim());
const migrationsDir = join(import.meta.dirname, "..", "migrations");
const targetMigration = "20261202041025_cloudy_gideon";

const migrationNames = () =>
  readdirSync(migrationsDir, { withFileTypes: true })
    .filter((entry) => entry.isDirectory())
    .map((entry) => entry.name)
    .sort();

const statements = (name: string) =>
  readFileSync(join(migrationsDir, name, "migration.sql"), "utf8")
    .split("--> statement-breakpoint")
    .map((statement) => statement.trim())
    .filter(Boolean);

let admin: mysql.Connection;
let database: string;
let connection: mysql.Connection;

const connect = async (withDatabase: boolean) => {
  const parsed = new URL(process.env.TEST_MYSQL_URL!);

  return mysql.createConnection({
    host: parsed.hostname,
    port: Number(parsed.port || 3306),
    user: decodeURIComponent(parsed.username),
    password: decodeURIComponent(parsed.password),
    ...(withDatabase ? { database } : {}),
    multipleStatements: false,
  });
};

const apply = async (names: ReadonlyArray<string>) => {
  for (const name of names)
    for (const statement of statements(name)) await connection.query(statement);
};

const indexColumns = async (name: string) => {
  const [rows] = await connection.query<RowDataPacket[]>(
    "SHOW INDEX FROM `user_vpp_assignment` WHERE Key_name = '" + name + "'",
  );

  return rows
    .sort((left, right) => Number(left.Seq_in_index) - Number(right.Seq_in_index))
    .map((row) => String(row.Column_name));
};

const createDatabase = async () => {
  database = "mattrax_migration_replay_" + Date.now() + "_" + Math.floor(Math.random() * 100000);
  await admin.query(
    "CREATE DATABASE `" + database + "` CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_ci",
  );
  connection = await connect(true);
};

const resetDatabase = async () => {
  await connection?.end();
  await admin.query("DROP DATABASE IF EXISTS `" + database + "`");
  await createDatabase();
};

describe.skipIf(!enabled)("MySQL migration replay", () => {
  beforeAll(async () => {
    admin = await connect(false);
    await createDatabase();
  }, 180_000);

  afterAll(async () => {
    await connection?.end();
    if (database) await admin?.query("DROP DATABASE IF EXISTS `" + database + "`");
    await admin?.end();
  });

  it("replays every migration and keeps the 3-column Apple Account index", async () => {
    await apply(migrationNames());

    expect(await indexColumns("user_vpp_assignment_apple_account_unique")).toEqual([
      "organization_id",
      "adam_id",
      "active_client_user_id",
    ]);

    const at = new Date("2026-12-02T00:00:00.000Z");
    await connection.query(
      "INSERT INTO organization (id, name, slug, created_at, updated_at) VALUES ('org-replay', 'Replay', 'replay', ?, ?)",
      [at, at],
    );
    for (const id of ["user-a", "user-b"])
      await connection.query(
        "INSERT INTO user (id, organization_id, name, email, source, disabled, created_at, updated_at) VALUES (?, 'org-replay', ?, ?, 'manual', 0, ?, ?)",
        [id, id, id + "@replay.test", at, at],
      );
    for (const [user, account] of [
      ["user-a", "a@replay.test"],
      ["user-b", "b@replay.test"],
    ] as const)
      await connection.query(
        "INSERT INTO user_vpp_assignment (organization_id, user_id, adam_id, client_user_id, state, created_at, updated_at) VALUES ('org-replay', ?, '42', ?, 'assigned', ?, ?)",
        [user, account, at, at],
      );

    const [counts] = await connection.query<RowDataPacket[]>(
      "SELECT COUNT(*) AS count FROM user_vpp_assignment WHERE organization_id = 'org-replay'",
    );
    expect(Number(counts[0]?.count)).toBe(2);
  }, 120_000);

  it("upgrades two existing seats without a duplicate-key failure", async () => {
    await resetDatabase();

    const names = migrationNames();
    const cutoff = names.indexOf(targetMigration);

    if (cutoff <= 0) throw new Error("seat-release migration is missing");

    await apply(names.slice(0, cutoff));

    const at = new Date("2026-12-02T00:00:00.000Z");
    await connection.query(
      "INSERT INTO organization (id, name, slug, created_at, updated_at) VALUES ('org-upgrade', 'Upgrade', 'upgrade', ?, ?)",
      [at, at],
    );
    for (const id of ["user-a", "user-b"])
      await connection.query(
        "INSERT INTO user (id, organization_id, name, email, source, disabled, created_at, updated_at) VALUES (?, 'org-upgrade', ?, ?, 'manual', 0, ?, ?)",
        [id, id, id + "@upgrade.test", at, at],
      );
    for (const [user, account] of [
      ["user-a", "a@upgrade.test"],
      ["user-b", "b@upgrade.test"],
    ] as const)
      await connection.query(
        "INSERT INTO user_vpp_assignment (organization_id, user_id, adam_id, client_user_id, state, created_at, updated_at) VALUES ('org-upgrade', ?, '42', ?, 'assigned', ?, ?)",
        [user, account, at, at],
      );

    await apply(names.slice(cutoff));

    expect(await indexColumns("user_vpp_assignment_apple_account_unique")).toEqual([
      "organization_id",
      "adam_id",
      "active_client_user_id",
    ]);
    const [counts] = await connection.query<RowDataPacket[]>(
      "SELECT COUNT(*) AS count FROM user_vpp_assignment WHERE organization_id = 'org-upgrade'",
    );
    expect(Number(counts[0]?.count)).toBe(2);
  }, 120_000);
}, 120_000);

