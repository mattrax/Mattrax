import { describe, expect, it } from "vitest";
import { runApnsIdentityCommand } from "./apnsIdentityCli.ts";
import type { ApnsIdentityQuery } from "./apnsIdentityCli.ts";
import type { D1QueryResult, D1Scalar } from "@mattrax/cloud-services/d1-http";

/**
 * A small D1-shaped store for the CLI contract. It recognises the command's
 * SQL statements rather than embedding a SQL engine, so the test covers the
 * command flow, pending discovery, upsert idempotency and revoke semantics.
 */
const makeQuery = () => {
  const license = {
    id: "lic_1",
    name: "Acme",
    status: "active",
    plan: "device",
  };
  const statements: Array<{ sql: string; params: ReadonlyArray<D1Scalar> }> = [];
  let approval:
    | {
        license_id: string;
        approved_at: number | null;
        approved_by: string;
        note: string | null;
        revoked_at: number | null;
        revoked_by: string | null;
        revoked_note: string | null;
        created_at: number;
        updated_at: number;
      }
    | undefined;

  const query: ApnsIdentityQuery = async (sql, params = []) => {
    statements.push({ sql, params });

    if (sql.includes("FROM services_deployment_license l")) {
      const matches = !params[0] || params[0] === license.id;

      return {
        rows: matches
          ? [
              {
                license_id: license.id,
                name: license.name,
                status: license.status,
                plan: license.plan,
                ...(approval ?? {}),
              },
            ]
          : [],
        changes: 0,
      } satisfies D1QueryResult;
    }

    if (sql.includes("FROM services_deployment_license WHERE")) {
      return params[0] === license.id
        ? ({ rows: [license], changes: 0 } satisfies D1QueryResult)
        : ({ rows: [], changes: 0 } satisfies D1QueryResult);
    }

    if (sql.startsWith("INSERT INTO services_apns_identity_approval")) {
      const now = Number(params[1]);

      approval = {
        license_id: String(params[0]),
        approved_at: now,
        approved_by: String(params[2]),
        note: params[3] === null ? null : String(params[3]),
        revoked_at: null,
        revoked_by: null,
        revoked_note: null,
        created_at: now,
        updated_at: now,
      };

      return { rows: [], changes: 1 } satisfies D1QueryResult;
    }

    if (sql.startsWith("UPDATE services_apns_identity_approval")) {
      if (!approval) return { rows: [], changes: 0 } satisfies D1QueryResult;

      approval = {
        ...approval,
        revoked_at: Number(params[0]),
        revoked_by: String(params[1]),
        revoked_note: params[2] === null ? null : String(params[2]),
        updated_at: Number(params[3]),
      };

      return { rows: [], changes: 1 } satisfies D1QueryResult;
    }

    if (sql.startsWith("DELETE FROM services_apns_identity_request"))
      return { rows: [], changes: 3 } satisfies D1QueryResult;

    if (sql.startsWith("DELETE FROM services_apns_identity_rate_limit"))
      return { rows: [], changes: 2 } satisfies D1QueryResult;

    throw new Error(`Unexpected SQL in CLI test: ${sql}`);
  };

  return {
    query,
    statements,
    approval: () => approval,
  };
};

describe("APNs identity approval CLI", () => {
  it("lists pending licences before an approval", async () => {
    const fixture = makeQuery();

    const listed = await runApnsIdentityCommand(["list"], fixture.query);

    expect(listed.code).toBe(0);
    expect(listed.lines.join("\n")).toContain("Acme");
    expect(listed.lines.join("\n")).toContain("pending");
  });

  it("approves, lists and revokes a deployment licence", async () => {
    const fixture = makeQuery();

    const approved = await runApnsIdentityCommand(
      ["approve", "--license", "lic_1", "--by", "ops@mattrax.test", "--note", "ticket 1003"],
      fixture.query,
    );

    expect(approved.code).toBe(0);
    expect(approved.lines.join("\n")).toContain("Approved APNs identity signing");
    expect(fixture.approval()).toMatchObject({
      license_id: "lic_1",
      approved_by: "ops@mattrax.test",
      note: "ticket 1003",
      revoked_at: null,
    });

    const listed = await runApnsIdentityCommand(["list"], fixture.query);

    expect(listed.code).toBe(0);
    expect(listed.lines.join("\n")).toContain("Acme");

    const revoked = await runApnsIdentityCommand(
      ["revoke", "--license", "lic_1", "--by", "ops@mattrax.test", "--note", "offboarded"],
      fixture.query,
    );

    expect(revoked.code).toBe(0);
    expect(fixture.approval()).toMatchObject({
      approved_by: "ops@mattrax.test",
      note: "ticket 1003",
      revoked_by: "ops@mattrax.test",
      revoked_note: "offboarded",
    });
    expect(fixture.approval()?.revoked_at).toBeTypeOf("number");
  });

  it("requires an accountable operator for approve and revoke", async () => {
    const fixture = makeQuery();

    const approved = await runApnsIdentityCommand(
      ["approve", "--license", "lic_1"],
      fixture.query,
    );
    expect(approved.code).toBe(1);
    expect(approved.lines.join("\n")).toContain("--by is required");

    await runApnsIdentityCommand(["approve", "--license", "lic_1", "--by", "ops"], fixture.query);
    const revoked = await runApnsIdentityCommand(["revoke", "--license", "lic_1"], fixture.query);

    expect(revoked.code).toBe(1);
    expect(revoked.lines.join("\n")).toContain("--by is required");
  });

  it("keeps approval idempotent for one licence", async () => {
    const fixture = makeQuery();

    await runApnsIdentityCommand(["approve", "--license", "lic_1", "--by", "a"], fixture.query);
    await runApnsIdentityCommand(["approve", "--license", "lic_1", "--by", "b"], fixture.query);

    expect(fixture.approval()?.approved_by).toBe("b");
    expect(fixture.statements.filter((item) => item.sql.startsWith("INSERT INTO")).length).toBe(2);
  });

  it("prunes request and rate-limit rows", async () => {
    const fixture = makeQuery();

    const pruned = await runApnsIdentityCommand(["prune", "--days", "30"], fixture.query);

    expect(pruned.code).toBe(0);
    expect(pruned.lines.join("\n")).toContain("Pruned 3 identity request(s) and 2 rate-limit row(s)");
  });

  it("rejects an unknown licence and a revoke without approval", async () => {
    const fixture = makeQuery();

    const missing = await runApnsIdentityCommand(
      ["approve", "--license", "missing", "--by", "ops"],
      fixture.query,
    );
    expect(missing.code).toBe(1);
    expect(missing.lines.join("\n")).toContain("No deployment licence found");

    const revoke = await runApnsIdentityCommand(
      ["revoke", "--license", "lic_1", "--by", "ops"],
      fixture.query,
    );
    expect(revoke.code).toBe(1);
    expect(revoke.lines.join("\n")).toContain("no approval to revoke");
  });
});
