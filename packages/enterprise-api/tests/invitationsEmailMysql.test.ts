import { describe, expect, it, beforeAll, afterAll } from "vitest";
import { MySqlDialect } from "drizzle-orm/mysql-core";
import { invitationMemberExistsWhere } from "../src/deviceSearchSql.js";
import { startMysqlFixture } from "../../enterprise-backend/tests/mysql.js";
import type { MysqlFixture } from "../../enterprise-backend/tests/mysql.js";
import { schema } from "./helpers.js";

/**
 * Opt-in parity check for the indexed membership lookup. The shared fixture
 * creates its database with the binary collation, so these tables pin the
 * production `utf8mb4_unicode_ci` collation explicitly: the invite lookup
 * relies on it to match addresses written before normalisation. Indexes match
 * production `account_email_unique` and
 * `member_account_organization_unique (account_id, organization_id)`.
 */
const enabled = Boolean(process.env.TEST_MYSQL_URL?.trim());

describe.skipIf(!enabled)("invite membership lookup on production collation", () => {
  let fixture: MysqlFixture;

  beforeAll(async () => {
    fixture = (await startMysqlFixture())!;

    await fixture.query(`CREATE TABLE account (
      id varchar(255) PRIMARY KEY,
      email varchar(320) NOT NULL,
      UNIQUE KEY account_email_unique (email)
    ) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci`);

    await fixture.query(`CREATE TABLE member (
      id varchar(255) PRIMARY KEY,
      organization_id varchar(255) NOT NULL,
      account_id varchar(255) NOT NULL,
      UNIQUE KEY member_account_organization_unique (account_id, organization_id)
    ) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci`);

    await fixture.query("INSERT INTO account (id, email) VALUES (?, ?)", [
      "account-legacy",
      "Legacy.User@Example.COM",
    ]);
    await fixture.query(
      "INSERT INTO member (id, organization_id, account_id) VALUES (?, ?, ?), (?, ?, ?)",
      ["member-legacy", "org-1", "account-legacy", "member-other", "org-2", "account-legacy"],
    );

    // Enough rows that the optimizer chooses the lookup indexes instead of
    // scanning these tiny-by-default fixture tables.
    await fixture.query("SET SESSION cte_max_recursion_depth = 3000");
    await fixture.query(`INSERT INTO account (id, email)
      WITH RECURSIVE seq AS (SELECT 1 AS n UNION ALL SELECT n + 1 FROM seq WHERE n < 2000)
      SELECT CONCAT('account-', n), CONCAT('user-', n, '@example.com') FROM seq`);
    await fixture.query(`INSERT INTO member (id, organization_id, account_id)
      SELECT CONCAT('member-', n), 'org-1', CONCAT('account-', n)
      FROM (WITH RECURSIVE seq AS (SELECT 1 AS n UNION ALL SELECT n + 1 FROM seq WHERE n < 2000)
        SELECT n FROM seq) numbers`);

    await fixture.query("ANALYZE TABLE account, member");
  });

  afterAll(async () => {
    await fixture?.dispose();
  });

  const queryFor = (tenantId: string, email: string) => {
    const condition = invitationMemberExistsWhere(schema, tenantId, email);
    const compiled = new MySqlDialect().sqlToQuery(condition);

    return {
      sql: `SELECT member.id AS id FROM account
        INNER JOIN member ON member.account_id = account.id
        WHERE ${compiled.sql}`,
      params: compiled.params,
    };
  };

  const matches = async (tenantId: string, email: string) => {
    const query = queryFor(tenantId, email);
    const rows = await fixture.query(query.sql, query.params);

    return rows.length;
  };

  it("matches a mixed-case legacy address from a normalised invite", async () => {
    expect(await matches("org-1", "legacy.user@example.com")).toBe(1);
    expect(await matches("org-1", "LEGACY.USER@EXAMPLE.COM")).toBe(1);
  });

  it("stays tenant-scoped and does not match another address", async () => {
    expect(await matches("org-2", "legacy.user@example.com")).toBe(1);
    expect(await matches("org-3", "legacy.user@example.com")).toBe(0);
    expect(await matches("org-1", "nobody@example.com")).toBe(0);
  });

  it("uses the production account/member indexes", async () => {
    const query = queryFor("org-1", "legacy.user@example.com");
    const rows = await fixture.query(`EXPLAIN ${query.sql}`, query.params);
    const keys = rows.map((row) => String(row.key ?? "")).join(",");

    expect(keys).toContain("account_email_unique");
    expect(keys).toContain("member_account_organization_unique");
    expect(rows.every((row) => row.type !== "ALL")).toBe(true);
  });
});
