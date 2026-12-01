import { describe, expect, it, beforeAll, afterAll } from "vitest";
import { MySqlDialect, MySqlSelectBase, MySqlSelectBuilder } from "drizzle-orm/mysql-core";
import type { SelectedFields } from "drizzle-orm/mysql-core";
import type { EnterpriseDb } from "@mattrax/enterprise-backend";
import { devicePrefixSearchCondition } from "../src/deviceSearchSql.js";
import { startMysqlFixture } from "../../enterprise-backend/tests/mysql.js";
import type { MysqlFixture } from "../../enterprise-backend/tests/mysql.js";
import { schema } from "./helpers.js";

/**
 * Opt-in plan check: the fake database can only assert the query shape, while
 * the point of prefix mode is the MySQL plan. TEST_MYSQL_URL must point at a
 * disposable loopback server (the shared fixture creates its own database).
 *
 * The table holds a 50k tenant and a 5k tenant so a selective and a broad
 * prefix are checked at both scales.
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

const planFor = async (
  fixture: MysqlFixture,
  organizationId: string,
  pattern: string,
): Promise<string> => {
  const condition = devicePrefixSearchCondition(schema, drizzleDb(), organizationId, pattern);
  const compiled = new MySqlDialect().sqlToQuery(condition);
  // Mirror the handler's outer WHERE: tenant scoping wraps the prefix
  // condition, and the plan must still start from the materialised matches.
  const rows = await fixture.query(
    `EXPLAIN ANALYZE SELECT id FROM device WHERE organization_id = ? AND (${compiled.sql})`,
    [organizationId, ...compiled.params],
  );

  return rows.map((row) => String(Object.values(row)[0])).join("\n");
};

const expectNoTenantScan = (plan: string) => {
  expect(plan).toMatch(/index lookup on device using PRIMARY/i);
  expect(plan).toMatch(/Union all materialize/);
  expect(plan).not.toMatch(/Table scan on device\b/);
  // Status is a filter, never a prefix branch: a broad status prefix made
  // MySQL abandon the index for the tenant's serial index.
  expect(plan).not.toMatch(/device_organization_status_idx/);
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

    await fixture.query("SET SESSION cte_max_recursion_depth = 60000");
    await fixture.query(`INSERT INTO device (id, organization_id, name, serial, dm_identifier, status)
      WITH RECURSIVE seq AS (
        SELECT 1 AS n
        UNION ALL SELECT n + 1 FROM seq WHERE n < 55000
      )
      SELECT CONCAT('dev-', n),
             IF(n <= 50000, 'org-1', 'org-2'),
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

  it("keeps a selective prefix on its column indexes at 50k devices", async () => {
    const plan = await planFor(fixture, "org-1", "MacBook Pro 49999%");

    expect(plan).toMatch(/device_organization_name_idx/);
    expect(plan).toMatch(/device_organization_serial_unique/);
    expect(plan).toMatch(/device_organization_dm_identifier_idx/);
    expectNoTenantScan(plan);
  });

  it("keeps a broad prefix on an indexed tenant range at 50k devices", async () => {
    const plan = await planFor(fixture, "org-1", "Design%");

    // A broad prefix legitimately reads many matches, and the optimizer may
    // walk the tenant-leading serial index instead of the name range. Either
    // way it is an index path, not a full-table or status-index scan.
    expect(plan).toMatch(/device_organization_(name_idx|serial_unique)/);
    expectNoTenantScan(plan);
  });

  it("keeps selective and broad prefixes on their indexes at 5k devices", async () => {
    const selective = await planFor(fixture, "org-2", "MacBook Pro 50007%");
    const broad = await planFor(fixture, "org-2", "Design%");

    expect(selective).toMatch(/device_organization_name_idx/);
    expectNoTenantScan(selective);
    expect(broad).toMatch(/device_organization_(name_idx|serial_unique)/);
    expectNoTenantScan(broad);
  });
});
