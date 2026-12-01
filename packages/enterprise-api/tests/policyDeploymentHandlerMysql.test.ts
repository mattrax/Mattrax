import { Effect } from "effect";
import { MySqlDialect } from "drizzle-orm/mysql-core";
import type { SQL } from "drizzle-orm";
import { describe, expect, it, beforeAll, afterAll } from "vitest";
import { createEnterpriseService } from "@mattrax/enterprise-api";
import { startMysqlFixture } from "../../enterprise-backend/tests/mysql.js";
import type { MysqlFixture } from "../../enterprise-backend/tests/mysql.js";
import { createPolicyDeploymentMysqlTables } from "./policyDeploymentMysqlSchema.js";
import {
  makeDb,
  makeTestEnterpriseConfig,
  makeTestR2,
  request,
  runEffect,
  schema,
} from "./helpers.js";

const enabled = Boolean(process.env.TEST_MYSQL_URL?.trim());
const origin = "https://enterprise.test";

type TestUser = {
  id: string;
  name: string;
  email: string;
  emailVerified: boolean;
  image: string | null;
  createdAt: Date;
  updatedAt: Date;
};

/**
 * The handler's metadata reads stay on the in-memory store; only the set-based
 * policy deployment queries execute against the MySQL fixture. That keeps the
 * test hermetic without applying every production migration to the fixture.
 */
const makeContext = (fixture: MysqlFixture) => {
  const db = makeDb();
  const now = new Date();
  const user: TestUser = {
    id: "user-1",
    name: "Owner",
    email: "owner@example.com",
    emailVerified: true,
    image: null,
    createdAt: now,
    updatedAt: now,
  };

  db.store.account.push(user);

  let executeCalls = 0;
  const execute = (query: SQL) => {
    executeCalls += 1;
    const compiled = new MySqlDialect().sqlToQuery(query);

    return Effect.tryPromise(() => fixture.query(compiled.sql, compiled.params));
  };

  (db as any).execute = execute;

  const auth = {
    requireUser: (input: any) => {
      const headers = input instanceof Request ? Object.fromEntries(input.headers) : input.headers;

      return headers.cookie ? Effect.succeed({ user }) : Effect.fail(new Error("unauthenticated"));
    },
    listApiTokens: () => Effect.succeed({ tokens: [] }),
    createApiToken: () => Effect.die("not used"),
    revokeApiToken: () => Effect.succeed({ status: "ok" }),
    requestEmailChange: () => Effect.succeed({ status: "ok" }),
    verifyEmailChange: () => Effect.succeed({ status: "ok" }),
    requireStepUp: () => Effect.void,
  };

  const service = createEnterpriseService(
    makeTestEnterpriseConfig({
      db,
      schema,
      origin,
      r2: makeTestR2(),
      auth: auth as any,
      authSecret: "policy-deployment-sql-test-secret",
      supportsSetBasedPolicySummary: true,
    }),
  );

  return {
    db,
    service,
    headers: { cookie: "mattrax_session=test" },
    executeCalls: () => executeCalls,
  };
};

describe.skipIf(!enabled)("policy deployment handler on MySQL", () => {
  let fixture: MysqlFixture | undefined;

  beforeAll(async () => {
    fixture = await startMysqlFixture();
    if (!fixture) return;

    await createPolicyDeploymentMysqlTables(fixture);
  }, 60_000);

  afterAll(async () => {
    await fixture?.dispose();
  });

  it("pages, counts and normalises offsets through the SQL branch", async () => {
    if (!fixture) throw new Error("MySQL fixture unavailable");

    const context = makeContext(fixture);
    const tenant = await runEffect(
      context.service.createTenant(request(context.headers), { name: "Acme", slug: "acme" }),
    );
    const policy = await runEffect(
      context.service.createPolicy(request(context.headers), tenant.id, { name: "Baseline" }),
    );

    // A variable-bearing payload skips the token comparison, so the seeded
    // declarations are delivered/failed on status alone.
    const deployment = context.db.store.policy_deployment.find(
      (row: any) => row.policyId === policy.id,
    );

    if (!deployment) throw new Error("policy deployment missing");
    deployment.snapshot = {
      "mttx.apple.declaration.files": { marker: "${device.name}" },
    };

    const timestamp = "2026-11-20 10:00:00.000";
    const devices = [
      ["d1", "a"],
      ["d2", "b"],
      ["d3", "c"],
      ["d4", "d"],
      ["d5", "e"],
    ] as const;

    for (const [id, name] of devices) {
      await fixture.query(
        "INSERT INTO device (id, organization_id, name, proto) VALUES (?, ?, ?, 'apple')",
        [id, tenant.id, name],
      );
      await fixture.query(
        "INSERT INTO device_apple (device_id, declaration_mode) VALUES (?, 'ddm')",
        [id],
      );
      await fixture.query(
        "INSERT INTO device_policy (device_id, policy_id, mode) VALUES (?, ?, 'include')",
        [id, policy.id],
      );
    }

    for (const [deviceId, valid] of [
      ["d1", "valid"],
      ["d2", "invalid"],
      ["d5", "valid"],
    ] as const)
      await fixture.query(
        "INSERT INTO device_declaration (device_id, identifier, valid, active, server_token, updated_at) VALUES (?, ?, ?, 1, NULL, ?)",
        [deviceId, `${policy.id}:mttx.apple.declaration.files`, valid, timestamp],
      );

    const first = await runEffect(
      context.service.getPolicyDeploymentDevices(
        request(context.headers),
        tenant.id,
        policy.id,
        "latest",
        { limit: 2, offset: 0 },
      ),
    );

    expect(context.executeCalls()).toBe(2);
    expect(first).toMatchObject({
      version: 1,
      state: "partial",
      offset: 0,
      nextOffset: 2,
      counts: {
        total: 5,
        scoped: 5,
        delivered: 2,
        pending: 2,
        failed: 1,
        notApplicable: 0,
        untracked: 0,
        notInScope: 0,
      },
    });
    expect(first.devices.map((device) => [device.deviceId, device.status])).toEqual([
      ["d2", "failed"],
      ["d3", "pending"],
    ]);
    expect(first.devices[0]?.reason).toBe("Invalid declaration: mttx.apple.declaration.files.");

    const middle = await runEffect(
      context.service.getPolicyDeploymentDevices(
        request(context.headers),
        tenant.id,
        policy.id,
        "1",
        { limit: 2, offset: 2 },
      ),
    );

    expect(context.executeCalls()).toBe(3);
    expect(middle.devices.map((device) => [device.deviceId, device.status])).toEqual([
      ["d4", "pending"],
      ["d1", "delivered"],
    ]);
    expect(middle.offset).toBe(2);
    expect(middle.nextOffset).toBe(4);

    // Past the end there is no page row to carry the window aggregates, so the
    // handler runs the counts query from the same CTE.
    const pastEnd = await runEffect(
      context.service.getPolicyDeploymentDevices(
        request(context.headers),
        tenant.id,
        policy.id,
        "latest",
        { limit: 2, offset: 10 },
      ),
    );

    expect(context.executeCalls()).toBe(5);
    expect(pastEnd.devices).toEqual([]);
    expect(pastEnd.offset).toBe(10);
    expect(pastEnd.nextOffset).toBeNull();
    expect(pastEnd.counts).toEqual(first.counts);
  });
});
