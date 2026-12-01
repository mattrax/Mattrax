import { describe, expect, it, beforeAll, afterAll } from "vitest";
import { MySqlDialect } from "drizzle-orm/mysql-core";
import { invitationMemberExistsWhere } from "@mattrax/enterprise-api";
import { startMysqlFixture } from "../../enterprise-backend/tests/mysql.js";
import type { MysqlFixture } from "../../enterprise-backend/tests/mysql.js";
import { schema } from "./helpers.js";

/**
 * Opt-in parity check for the indexed membership lookup. The shared fixture
 * creates its database with the binary collation, so these tables pin the
 * production `utf8mb4_unicode_ci` collation explicitly: the invite lookup
 * relies on it to match addresses written before normalisation.
 */
const enabled = Boolean(process.env.TEST_MYSQL_URL?.trim());

describe.skipIf(!enabled)("invite membership lookup on production collation", () => {
  let fixture: MysqlFixture;

  beforeAll(async () => {
    fixture = (await startMysqlFixture())!;

    await fixture.query(`CREATE TABLE account (
      id varchar(255) PRIMARY KEY,
      email varchar(320) NOT NULL
    ) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci`);

    await fixture.query(`CREATE TABLE member (
      id varchar(255) PRIMARY KEY,
      organization_id varchar(255) NOT NULL,
      account_id varchar(255) NOT NULL,
      KEY member_organization_account (organization_id, account_id)
    ) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci`);

    await fixture.query(
      "INSERT INTO account (id, email) VALUES (?, ?), (?, ?)",
      ["account-legacy", "Legacy.User@Example.COM", "account-other", "other@example.com"],
    );
    await fixture.query(
      "INSERT INTO member (id, organization_id, account_id) VALUES (?, ?, ?), (?, ?, ?)",
      [
        "member-legacy",
        "org-1",
        "account-legacy",
        "member-other",
        "org-2",
        "account-legacy",
      ],
    );
  });

  afterAll(async () => {
    await fixture?.dispose();
  });

  const matches = async (tenantId: string, email: string) => {
    const condition = invitationMemberExistsWhere(schema, tenantId, email);
    const compiled = new MySqlDialect().sqlToQuery(condition);
    const rows = await fixture.query(
      `SELECT member.id AS id FROM account
       INNER JOIN member ON member.account_id = account.id
       WHERE ${compiled.sql}`,
      compiled.params,
    );

    return rows.length;
  };

  it("matches a mixed-case legacy address from a normalised invite", async () => {
    expect(await matches("org-1", "legacy.user@example.com")).toBe(1);
    expect(await matches("org-1", "  LEGACY.USER@EXAMPLE.COM  ".trim())).toBe(1);
  });

  it("stays tenant-scoped and does not match another address", async () => {
    expect(await matches("org-2", "legacy.user@example.com")).toBe(1);
    expect(await matches("org-3", "legacy.user@example.com")).toBe(0);
    expect(await matches("org-1", "nobody@example.com")).toBe(0);
  });
});
