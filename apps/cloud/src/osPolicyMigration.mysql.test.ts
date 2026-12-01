import { readFileSync } from "node:fs";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { startMysqlFixture } from "../../../packages/enterprise-backend/tests/mysql.js";
import type { MysqlFixture } from "../../../packages/enterprise-backend/tests/mysql.js";

const enabled = Boolean(process.env.TEST_MYSQL_URL?.trim());

const ddlSql = readFileSync(
  new URL("../migrations/20261201102853_nice_rachel_grey/migration.sql", import.meta.url),
  "utf8",
);
const dataSql = readFileSync(
  new URL("../migrations/20261201105500_os-policy-backfill/migration.sql", import.meta.url),
  "utf8",
);

const statements = (sql: string) =>
  sql
    .split("--> statement-breakpoint")
    .map((statement) => statement.trim())
    .filter((statement) => statement.length > 0);

const ddlStatements = statements(ddlSql);
const dataStatements = statements(dataSql).filter((statement) =>
  statement.includes("INSERT"),
);

const expectedSavedAtMs = Date.UTC(2026, 10, 20, 12, 0, 0);

describe.skipIf(!enabled)("OS policy migration anchors on MySQL", () => {
  let fixture: MysqlFixture;

  beforeAll(async () => {
    const started = await startMysqlFixture();

    if (!started) throw new Error("TEST_MYSQL_URL did not start a fixture");

    fixture = started;

    await fixture.query(`CREATE TABLE policy (
      id varchar(255) PRIMARY KEY,
      organization_id varchar(255) NOT NULL,
      name varchar(255) NOT NULL,
      notes text,
      priority int NOT NULL DEFAULT 0,
      enabled boolean NOT NULL DEFAULT true,
      created_at datetime(3) NOT NULL,
      updated_at datetime(3) NOT NULL
    ) ENGINE=InnoDB`);

    await fixture.query(`CREATE TABLE configuration (
      kind varchar(255) NOT NULL,
      policy_id varchar(255) NOT NULL,
      scope varchar(16) NOT NULL DEFAULT 'device',
      data json NOT NULL,
      hash varchar(255) NOT NULL,
      PRIMARY KEY (kind, policy_id)
    ) ENGINE=InnoDB`);

    await fixture.query(`CREATE TABLE tenant_os_policy (
      organization_id varchar(255) NOT NULL,
      platform varchar(16) NOT NULL,
      minimum_version varchar(64),
      enforcement varchar(16) NOT NULL DEFAULT 'off',
      deferral_days int NOT NULL DEFAULT 0,
      updated_at datetime(3) NOT NULL,
      PRIMARY KEY (organization_id, platform)
    ) ENGINE=InnoDB`);

    await fixture.query(
      "INSERT INTO tenant_os_policy (organization_id, platform, minimum_version, enforcement, deferral_days, updated_at) VALUES ('org-1', 'macos', '15.0', 'enforce', 7, '2026-11-20 12:00:00.000')",
    );
  });

  afterAll(async () => {
    await fixture?.dispose();
  });

  const savedAt = async () => {
    const rows = await fixture.query(
      "SELECT JSON_EXTRACT(data, '$.savedAtMs') AS savedAtMs, hash FROM configuration WHERE policy_id = 'pl_osupdates_org-1'",
    );
    const row = rows[0] as { savedAtMs: number; hash: string } | undefined;

    return { savedAtMs: Number(row?.savedAtMs), hash: row?.hash };
  };

  it("stores the same UTC anchor under UTC and a +03:00 session", async () => {
    await fixture.query("SET time_zone = '+03:00'");

    // DDL replay must be safe after a crash between the ALTER and the index.
    for (let pass = 0; pass < 2; pass++)
      for (const statement of ddlStatements) await fixture.query(statement);

    for (const statement of dataStatements) await fixture.query(statement);

    const plusThree = await savedAt();

    expect(plusThree.savedAtMs).toBe(expectedSavedAtMs);

    await fixture.query("SET time_zone = '+00:00'");

    for (const statement of dataStatements) await fixture.query(statement);

    const utc = await savedAt();

    expect(utc.savedAtMs).toBe(expectedSavedAtMs);
    expect(utc.hash).toBe(plusThree.hash);
  });
});
