import { describe, expect, it, beforeAll, afterAll } from "vitest";
import { MySqlDialect, MySqlSelectBase, MySqlSelectBuilder } from "drizzle-orm/mysql-core";
import type { SelectedFields } from "drizzle-orm/mysql-core";
import { devicePrefixSearchCondition } from "@mattrax/enterprise-api";
import type { EnterpriseDb } from "@mattrax/enterprise-backend";
import { startMysqlFixture } from "../../enterprise-backend/tests/mysql.js";
import type { MysqlFixture } from "../../enterprise-backend/tests/mysql.js";
import { schema } from "./helpers.js";

/**
 * Opt-in plan check: the fake database can only assert the query shape, while
 * the point of prefix mode is the MySQL plan. TEST_MYSQL_URL must point at a
 * disposable loopback server (the shared fixture creates its own database).
 */
const enabled = Boolean(process.env.TEST_MYSQL_URL?.trim());

/**
 * The minimum select surface `devicePrefixSearchCondition` uses. A session is
 * intentionally absent: this test only compiles SQL, the fixture executes it.
 */
const drizzleDb = () => {
  const dialect = new MySqlDialect();

  // oxlint-disable-next-line quality/no-chained-type-assertions -- the fixture only needs select(); the driver's HKT types cannot be built without a session.
  return {
    select: (fields: SelectedFields | undefined) =>
      new MySqlSelectBuilder({ fields, session: undefined, dialect }, MySqlSelectBase),
  } as unknown as Pick<EnterpriseDb, "select">;
};

const planFor = async (fixture: MysqlFixture, condition: ReturnType<typeof devicePrefixSearchCondition>) => {
  const compiled = new MySqlDialect().sqlToQuery(condition);
  // Mirror the handler's outer WHERE: tenant scoping wraps the prefix
  // condition, and the plan must still start from the materialised matches.
  const rows = await fixture.query(
    `EXPLAIN ANALYZE SELECT id FROM device WHERE organization_id = ? AND (${compiled.sql})`,
    ["org-1", ...compiled.params],
  );

  return rows.map((row) => String(Object.values(row)[0])).join("\n");
};

describe.skipIf(!enabled)("device prefix search uses the B-tree indexes", () => {
  let fixture: MysqlFixture;

  beforeAll(async () => {
    fixture = (await startMysqlFixture())!;

    await fixture.query(`CREATE TABLE device (
      id varchar(255) PRIMARY KEY,
      organization_id varchar(255) NOT NULL,
      name varchar(255) NOT NULL,
      serial varchar(255) NOT NULL,
      dm_identifier varchar(255),
      status varchar(32) NOT NULL,
      UNIQUE KEY device_organization_serial_unique (organization_id, serial),
      KEY device_organization_name_idx (organization_id, name),
      KEY device_organization_dm_identifier_idx (organization_id, dm_identifier),
      KEY device_organization_status_idx (organization_id, status, name)
    ) ENGINE=InnoDB`);

    await fixture.query("SET SESSION cte_max_recursion_depth = 7000");
    await fixture.query(`INSERT INTO device (id, organization_id, name, serial, dm_identifier, status)
      WITH RECURSIVE seq AS (
        SELECT 1 AS n
        UNION ALL SELECT n + 1 FROM seq WHERE n < 5000
      )
      SELECT CONCAT('dev-', n),
             'org-1',
             CONCAT(IF(n % 7 = 0, 'MacBook Pro ', IF(n % 5 = 0, 'Build Server ', 'Design Laptop ')), n),
             CONCAT('SER-', n),
             CONCAT('DM-', n),
             IF(n % 9 = 0, 'unenrolling', 'enrolled')
      FROM seq`);
    await fixture.query("ANALYZE TABLE device");
  });

  afterAll(async () => {
    await fixture?.dispose();
  });

  it("turns each prefix column into its own range and joins matches by id", async () => {
    const plan = await planFor(
      fixture,
      devicePrefixSearchCondition(schema, drizzleDb(), "org-1", "MacBook Pro 7777%", []),
    );

    // Every branch is a range on its own tenant-leading index...
    expect(plan).toMatch(/device_organization_name_idx/);
    expect(plan).toMatch(/device_organization_serial_unique/);
    expect(plan).toMatch(/device_organization_dm_identifier_idx/);

    // ...and the outer query only looks up the materialised ids by primary key.
    expect(plan).toMatch(/Union materialize/);
    expect(plan).toMatch(/index lookup on device using PRIMARY/i);
    expect(plan).not.toMatch(/Table scan on device\b/);
  });

  it("keeps the status branch on its own index instead of scanning", async () => {
    const plan = await planFor(
      fixture,
      devicePrefixSearchCondition(schema, drizzleDb(), "org-1", "no-such-prefix%", [
        "unenrolling",
      ]),
    );

    expect(plan).toMatch(/device_organization_status_idx/);
    expect(plan).toMatch(/Covering index range scan|Index range scan/);
  });
});
