import { describe, expect, it, beforeAll, afterAll } from "vitest";
import { MySqlDialect } from "drizzle-orm/mysql-core";
import { deviceFullTextMatchCondition, normalizeDeviceSearchText } from "../src/deviceSearchSql.js";
import { startMysqlFixture } from "../../enterprise-backend/tests/mysql.js";
import type { MysqlFixture } from "../../enterprise-backend/tests/mysql.js";

/**
 * Opt-in parity check between the LIKE substring plan and the ngram FULLTEXT
 * candidate plan. FULLTEXT only narrows candidates; the LIKE OR remains the
 * exact predicate, so these must return identical ids for every representative
 * term, including punctuation, short terms and non-ASCII input.
 */
const enabled = Boolean(process.env.TEST_MYSQL_URL?.trim());

const COLUMNS = [
  "name",
  "physical_name",
  "serial",
  "model",
  "model_identifier",
  "dm_identifier",
  "asset_tag",
  "notes",
  "os_version",
  "os_edition",
  "os_build",
] as const;

const likePattern = (term: string) =>
  COLUMNS.map((column) => `\`${column}\` LIKE '${term}'`).join(" OR ");

const TERMS = [
  "Design",
  "design",
  "DESIGN",
  "Ser-1234",
  "ser-1234",
  "49999",
  "14.4",
  "SER-1234",
  "42",
  "23E42",
  "ASSET-42",
  "the",
  "MacBook",
  "café",
  "a",
  "!",
  "Design Team",
  "sonoma",
  "STOP-1",
];

describe.skipIf(!enabled)("device FULLTEXT substring parity", () => {
  let fixture: MysqlFixture;

  beforeAll(async () => {
    fixture = (await startMysqlFixture())!;

    await fixture.query(`CREATE TABLE device (
      id varchar(255) PRIMARY KEY,
      organization_id varchar(255) NOT NULL,
      name varchar(255) NOT NULL,
      physical_name varchar(255),
      serial varchar(255) NOT NULL,
      model varchar(255),
      model_identifier varchar(255),
      dm_identifier varchar(255),
      asset_tag varchar(255),
      notes text,
      os_version varchar(255),
      os_edition varchar(255),
      os_build varchar(255),
      status varchar(32) NOT NULL,
      search_org varchar(255),
      search_document text GENERATED ALWAYS AS (
        REGEXP_REPLACE(
          LOWER(CONCAT_WS(' ',
            name, physical_name, serial, model, model_identifier,
            dm_identifier, asset_tag, notes, os_version, os_edition, os_build
          )),
          '[^a-z0-9]+',
          ''
        )
      ) STORED,
      FULLTEXT KEY device_search_document_fulltext (search_org, search_document) WITH PARSER ngram
    ) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_0900_ai_ci`);

    await fixture.query(`INSERT INTO device (id, organization_id, name, physical_name, serial, model, model_identifier, dm_identifier, asset_tag, notes, os_version, os_edition, os_build, status, search_org) VALUES
      ('special-1','org-1','The Design Machine','physical 1','SER-1234','Jumbo Model','Model-ID-1','DM-1','ASSET-42','Loaner note for design team','14.4.1','Sonoma','23E42','enrolled','org1'),
      ('special-2','org-1','Café Laptop','physical 2','STOP-1','Model 2','Model-ID-2','DM-2',NULL,'The quick brown fox','15.1','Sequoia','23E1','enrolled','org1'),
      ('other-tenant','org-2','Design Decoy','physical 3','OTHER-1','Model 3','Model-ID-3','DM-3',NULL,'Design note','15.2','Sequoia','23E2','enrolled','org2')`);

    await fixture.query("SET SESSION cte_max_recursion_depth = 6000");
    await fixture.query(`INSERT INTO device (id, organization_id, name, physical_name, serial, model, model_identifier, dm_identifier, asset_tag, notes, os_version, os_edition, os_build, status, search_org)
      WITH RECURSIVE seq AS (SELECT 1 AS n UNION ALL SELECT n + 1 FROM seq WHERE n < 5000)
      SELECT CONCAT('dev-', n), 'org-1',
             CONCAT(IF(n % 7 = 0, 'MacBook Pro ', IF(n % 5 = 0, 'Build Server ', 'Design Laptop ')), n),
             CONCAT('physical ', n), CONCAT('SER-', n),
             IF(n % 11 = 0, 'Jumbo Model', CONCAT('Model ', n % 40)),
             CONCAT('Model-ID-', n % 40), CONCAT('DM-', n),
             IF(n % 13 = 0, 'ASSET-42', NULL),
             IF(n % 17 = 0, 'Loaner note for design team', NULL),
             CONCAT('14.', n % 5, '.', n % 9),
             IF(n % 3 = 0, 'Sonoma', 'Sequoia'), CONCAT('23E', n % 300),
             IF(n % 9 = 0, 'unenrolling', 'enrolled'), 'org1'
      FROM seq`);

    await fixture.query(
      "CREATE TABLE enterprise_group (id varchar(255) PRIMARY KEY, organization_id varchar(255) NOT NULL, name varchar(255) NOT NULL) ENGINE=InnoDB",
    );
    await fixture.query(
      "CREATE TABLE group_device (group_id varchar(255) NOT NULL, device_id varchar(255) NOT NULL, PRIMARY KEY (group_id, device_id)) ENGINE=InnoDB",
    );
    await fixture.query(
      "CREATE TABLE device_attribute (organization_id varchar(255) NOT NULL, device_id varchar(255) NOT NULL, value text) ENGINE=InnoDB",
    );
    await fixture.query(
      "CREATE TABLE device_local_account (organization_id varchar(255) NOT NULL, device_id varchar(255) NOT NULL, username varchar(255) NOT NULL) ENGINE=InnoDB",
    );
    await fixture.query(
      "INSERT INTO enterprise_group (id, organization_id, name) VALUES ('group-design', 'org-1', 'Design Guild')",
    );
    await fixture.query(
      "INSERT INTO group_device (group_id, device_id) VALUES ('group-design', 'special-1')",
    );
    await fixture.query(
      "INSERT INTO device_attribute (organization_id, device_id, value) VALUES ('org-1', 'special-2', 'Platform Design')",
    );
    await fixture.query(
      "INSERT INTO device_local_account (organization_id, device_id, username) VALUES ('org-1', 'dev-1', 'designer')",
    );

    const [tokenSize] = await fixture.query("SELECT @@ngram_token_size AS size");
    expect(Number(tokenSize?.size)).toBe(2);

    const [inserted] = await fixture.query("SELECT COUNT(*) AS count FROM device");
    expect(Number(inserted?.count)).toBe(5003);

    await fixture.query("ANALYZE TABLE device");
  });

  afterAll(async () => {
    await fixture?.dispose();
  });

  const query = (term: string) => {
    const like = likePattern(`%${term}%`);
    const normalized = normalizeDeviceSearchText(term);
    const fullText =
      normalized.length >= 4
        ? `MATCH(search_org, search_document) AGAINST (${JSON.stringify(`+org1 +"${normalized}"`)} IN BOOLEAN MODE) AND (${like})`
        : `(${like})`;

    return {
      like: `SELECT id FROM device WHERE organization_id = 'org-1' AND (${like}) ORDER BY id`,
      fullText: `SELECT id FROM device WHERE organization_id = 'org-1' AND ${fullText} ORDER BY id`,
    };
  };

  it("returns the same ids for every representative term", async () => {
    for (const term of TERMS) {
      const sql = query(term);
      const liked = await fixture.query(sql.like);
      const matched = await fixture.query(sql.fullText);
      const ids = (rows: ReadonlyArray<unknown>) =>
        rows.map((row) => String((row as { id?: unknown }).id));

      expect(ids(matched), term).toEqual(ids(liked));
    }
  });

  it("matches the LIKE plan through the handler's selective union", async () => {
    const term = "Design";
    const normalized = normalizeDeviceSearchText(term);
    const like = likePattern(`%${term}%`);
    const fullText = `MATCH(search_org, search_document) AGAINST (${JSON.stringify(
      `+org1 +"${normalized}"`,
    )} IN BOOLEAN MODE) AND (${like})`;

    const groupHits =
      "id IN (SELECT gd.device_id FROM group_device gd JOIN enterprise_group g ON g.id = gd.group_id WHERE g.organization_id = 'org-1' AND g.name LIKE '%Design%')";
    const attributeHits =
      "id IN (SELECT da.device_id FROM device_attribute da WHERE da.organization_id = 'org-1' AND da.value LIKE '%Design%')";
    const localHits =
      "id IN (SELECT dla.device_id FROM device_local_account dla WHERE dla.organization_id = 'org-1' AND dla.username LIKE '%Design%')";

    const union = `SELECT id FROM device WHERE organization_id = 'org-1' AND id IN (
      SELECT id FROM (
        SELECT id FROM device WHERE organization_id = 'org-1' AND ${fullText}
        UNION ALL SELECT id FROM device WHERE organization_id = 'org-1' AND ${groupHits}
        UNION ALL SELECT id FROM device WHERE organization_id = 'org-1' AND ${attributeHits}
        UNION ALL SELECT id FROM device WHERE organization_id = 'org-1' AND ${localHits}
      ) hits
    ) ORDER BY id`;
    const likePlan = `SELECT id FROM device WHERE organization_id = 'org-1' AND (${like} OR ${groupHits} OR ${attributeHits} OR ${localHits}) ORDER BY id`;
    const ids = (rows: ReadonlyArray<unknown>) =>
      rows.map((row) => String((row as { id?: unknown }).id));

    expect(ids(await fixture.query(union))).toEqual(ids(await fixture.query(likePlan)));
  });

  it("scopes the FULLTEXT candidate set to the organisation token", async () => {
    const rowsFor = (org: string) =>
      fixture.query(
        `SELECT organization_id FROM device WHERE MATCH(search_org, search_document) AGAINST (${JSON.stringify(
          `+${normalizeDeviceSearchText(org)} +"design"`,
        )} IN BOOLEAN MODE)`,
      );

    const own = await rowsFor("org-2");
    const foreign = await rowsFor("org-1");

    expect(own.length).toBeGreaterThan(0);
    expect(own.every((row) => row.organization_id === "org-2")).toBe(true);
    expect(foreign.length).toBeGreaterThan(0);
    expect(foreign.every((row) => row.organization_id === "org-1")).toBe(true);
  });

  it("compiles the FULLTEXT predicate through the handler helper", () => {
    const normalized = normalizeDeviceSearchText("SER-1234");
    const compiled = new MySqlDialect().sqlToQuery(
      deviceFullTextMatchCondition("org1", normalized),
    );

    expect(compiled.sql).toMatch(/match\(.*search_document.*\) against/i);
    expect(compiled.params).toEqual(['+org1 +"ser1234"', "ser1234"]);
  });
});
