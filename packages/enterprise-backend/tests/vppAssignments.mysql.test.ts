import { afterAll, beforeAll, beforeEach, describe, expect, it } from "vitest";
import type { RowDataPacket } from "mysql2/promise";
import { startMysqlFixture } from "./mysql.ts";
import type { MysqlFixture } from "./mysql.ts";

/**
 * The user VPP uniqueness rule is enforced by MySQL, not by the service: a
 * concurrent assign or a retried batch must not consume two seats for one Apple
 * Account, while a revoked row must not block a later reassignment.
 *
 * Opt-in like the other MySQL suites (TEST_MYSQL_URL, loopback only).
 */
describe.skipIf(!process.env.TEST_MYSQL_URL)("user VPP assignment constraints", () => {
  let fixture: MysqlFixture;

  beforeAll(async () => {
    fixture = (await startMysqlFixture())!;

    await fixture.query(`CREATE TABLE vpp_org (
      id varchar(255) PRIMARY KEY
    ) ENGINE=InnoDB`);

    await fixture.query(`CREATE TABLE vpp_user (
      id varchar(255) PRIMARY KEY,
      organization_id varchar(255) NOT NULL,
      email varchar(320) NOT NULL,
      CONSTRAINT vpp_user_org_fk FOREIGN KEY (organization_id)
        REFERENCES vpp_org(id) ON DELETE CASCADE
    ) ENGINE=InnoDB`);

    await fixture.query(`CREATE TABLE user_vpp_assignment (
      organization_id varchar(255) NOT NULL,
      user_id varchar(255) NOT NULL,
      adam_id varchar(32) NOT NULL,
      client_user_id varchar(320),
      active_client_user_id varchar(320) GENERATED ALWAYS AS (
        case when state = 'assigned' then client_user_id else null end
      ) STORED,
      state varchar(16) NOT NULL DEFAULT 'assigned',
      created_at datetime(3) NOT NULL,
      updated_at datetime(3) NOT NULL,
      CONSTRAINT user_vpp_assignment_pk PRIMARY KEY (organization_id, user_id, adam_id),
      CONSTRAINT user_vpp_assignment_apple_account_unique
        UNIQUE INDEX (organization_id, adam_id, active_client_user_id),
      INDEX user_vpp_assignment_user_idx (user_id),
      CONSTRAINT user_vpp_assignment_org_fk FOREIGN KEY (organization_id)
        REFERENCES vpp_org(id) ON DELETE CASCADE,
      CONSTRAINT user_vpp_assignment_user_fk FOREIGN KEY (user_id)
        REFERENCES vpp_user(id) ON DELETE CASCADE
    ) ENGINE=InnoDB`);
  });

  beforeEach(async () => {
    await fixture.query("DELETE FROM user_vpp_assignment");
    await fixture.query("DELETE FROM vpp_user");
    await fixture.query("DELETE FROM vpp_org");
    await fixture.query("INSERT INTO vpp_org (id) VALUES ('org-1')");
    await fixture.query(
      "INSERT INTO vpp_user (id, organization_id, email) VALUES ('user-1', 'org-1', 'alice@example.com'), ('user-2', 'org-1', 'bob@example.com')",
    );
  });

  afterAll(async () => {
    await fixture?.dispose();
  });

  const insert = (
    userId: string,
    clientUserId: string | null,
    state = "assigned",
  ) =>
    fixture.query(
      `INSERT INTO user_vpp_assignment
        (organization_id, user_id, adam_id, client_user_id, state, created_at, updated_at)
       VALUES ('org-1', ?, '42', ?, ?, UTC_TIMESTAMP(3), UTC_TIMESTAMP(3))`,
      [userId, clientUserId, state],
    );

  it("rejects a second active row for one Apple Account", async () => {
    await insert("user-1", "alice@example.com");

    await expect(insert("user-2", "alice@example.com")).rejects.toThrow(/Duplicate entry/);
  });

  it("lets only one of two concurrent assigns win for one Apple Account", async () => {
    const results = await Promise.allSettled([
      insert("user-1", "alice@example.com"),
      insert("user-2", "alice@example.com"),
    ]);

    expect(results.filter((result) => result.status === "fulfilled")).toHaveLength(1);
    expect(results.filter((result) => result.status === "rejected")).toHaveLength(1);
    expect(
      Number(
        (
          await fixture.query<RowDataPacket[]>(
            "SELECT COUNT(*) AS count FROM user_vpp_assignment",
          )
        )[0]?.count,
      ),
    ).toBe(1);
  });

  it("allows reassignment after the previous row is revoked", async () => {
    await insert("user-1", "alice@example.com");
    await fixture.query(
      "UPDATE user_vpp_assignment SET state = 'revoked' WHERE user_id = 'user-1'",
    );

    await expect(insert("user-2", "alice@example.com")).resolves.toBeDefined();
  });

  it("stores many failed rows with no Apple Account", async () => {
    await insert("user-1", null, "failed");
    await expect(insert("user-2", null, "failed")).resolves.toBeDefined();
  });

  it("cascades on directory user and tenant deletion", async () => {
    await insert("user-1", "alice@example.com");
    await fixture.query("DELETE FROM vpp_user WHERE id = 'user-1'");
    expect(
      Number(
        (
          await fixture.query<RowDataPacket[]>(
            "SELECT COUNT(*) AS count FROM user_vpp_assignment",
          )
        )[0]?.count,
      ),
    ).toBe(0);

    await insert("user-2", "bob@example.com");
    await fixture.query("DELETE FROM vpp_org WHERE id = 'org-1'");
    expect(
      Number(
        (
          await fixture.query<RowDataPacket[]>(
            "SELECT COUNT(*) AS count FROM user_vpp_assignment",
          )
        )[0]?.count,
      ),
    ).toBe(0);
  });
});
