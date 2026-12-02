import { readFileSync } from "node:fs";
import { describe, expect, it, beforeAll, afterAll } from "vitest";
import { startMysqlFixture } from "../../enterprise-backend/tests/mysql.js";
import type { MysqlFixture } from "../../enterprise-backend/tests/mysql.js";

/**
 * Opt-in execution of the real FULLTEXT migration against pre-migration rows.
 * The table starts with a 65,000-character note, so a text search_document
 * would overflow (error 1406). The test then re-applies the migration to prove
 * the guarded steps are resumable after a partial failure.
 */
const enabled = Boolean(process.env.TEST_MYSQL_URL?.trim());

const migration = readFileSync(
  new URL(
    "../../../apps/cloud/migrations/20261201125736_device-fulltext-search/migration.sql",
    import.meta.url,
  ),
  "utf8",
);

const statements = migration
  .split("--> statement-breakpoint")
  .map((statement) => statement.trim())
  .filter(Boolean);

describe.skipIf(!enabled)("device FULLTEXT migration", () => {
  let fixture: MysqlFixture;

  beforeAll(async () => {
    fixture = (await startMysqlFixture())!;

    await fixture.query(`CREATE TABLE device (
      id varchar(255) PRIMARY KEY,
      organization_id varchar(255) NOT NULL,
      name varchar(255) NOT NULL,
      physical_name varchar(255),
      serial varchar(255),
      model varchar(255),
      model_identifier varchar(255),
      dm_identifier varchar(255),
      asset_tag varchar(255),
      notes text,
      os_version varchar(255),
      os_edition varchar(255),
      os_build varchar(255)
    ) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_0900_ai_ci`);

    const fill = (character: string) => character.repeat(255);

    await fixture.query(
      `INSERT INTO device (id, organization_id, name, physical_name, serial, model, model_identifier, dm_identifier, asset_tag, notes, os_version, os_edition, os_build)
       VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)`,
      [
        "max-note",
        "Org-Legacy",
        fill("a"),
        fill("b"),
        "SER-0001",
        fill("c"),
        fill("d"),
        fill("e"),
        fill("f"),
        `needle ${"a".repeat(65_000)}`,
        fill("g"),
        fill("h"),
        fill("i"),
      ],
    );

    for (const statement of statements) await fixture.query(statement);
  });

  afterAll(async () => {
    await fixture?.dispose();
  });

  it("stores the generated document in mediumtext without truncation", async () => {
    const [row] = await fixture.query(
      "SELECT CHAR_LENGTH(search_document) AS length, search_org FROM device WHERE id = 'max-note'",
    );

    expect(Number(row?.length)).toBeGreaterThan(65_535);
    expect(row?.search_org).toBe("orglegacy");

    const [column] = await fixture.query(
      "SELECT data_type AS dataType FROM information_schema.columns WHERE table_schema = ? AND table_name = 'device' AND column_name = 'search_document'",
      [fixture.database],
    );

    expect(column?.dataType).toBe("mediumtext");
  });

  it("indexes the pre-migration row and the trigger fills new rows", async () => {
    const found = await fixture.query(
      `SELECT id FROM device WHERE MATCH(search_org, search_document)
       AGAINST ('+orglegacy +"needle"' IN BOOLEAN MODE)`,
    );

    expect(found.map((row) => row.id)).toContain("max-note");

    await fixture.query(
      `INSERT INTO device (id, organization_id, name, serial, notes)
       VALUES ('new-row', 'Org-New', 'New Device', 'SER-0002', 'fresh note')`,
    );

    const [created] = await fixture.query(
      "SELECT search_org FROM device WHERE id = 'new-row'",
    );

    expect(created?.search_org).toBe("orgnew");
  });

  it("is resumable on an already-upgraded table", async () => {
    for (const statement of statements) await fixture.query(statement);

    const [row] = await fixture.query(
      "SELECT CHAR_LENGTH(search_document) AS length FROM device WHERE id = 'max-note'",
    );

    expect(Number(row?.length)).toBeGreaterThan(65_535);
  });
});
