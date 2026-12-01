import { Effect } from "effect";
import { describe, expect, it } from "vitest";
import { createEnterpriseService, PolicySummaryCache } from "@mattrax/enterprise-api";
import {
  makeDb,
  makeTestEnterpriseConfig,
  makeTestR2,
  request,
  runEffect,
  schema,
} from "./helpers.js";

const origin = "https://enterprise.test";
const headers = { cookie: "mattrax_session=test" };
const timestamp = new Date("2026-11-01T00:00:00.000Z");

const seed = () => {
  const db = makeDb();

  db.store.account.push({
    id: "user-1",
    name: "Owner",
    email: "owner@example.com",
    emailVerified: true,
    image: null,
    createdAt: timestamp,
    updatedAt: timestamp,
  });
  db.store.organization.push({
    id: "org-1",
    name: "Acme",
    slug: "acme",
    requireMfa: false,
    createdAt: timestamp,
    updatedAt: timestamp,
  });
  db.store.member.push({
    id: "member-1",
    organizationId: "org-1",
    accountId: "user-1",
    role: "owner",
    customRoleId: null,
    createdAt: timestamp,
    updatedAt: timestamp,
  });

  for (const [id, name] of [
    ["policy-1", "Alpha"],
    ["policy-2", "Mike"],
    ["policy-3", "Zulu"],
  ] as const)
    db.store.policy.push({
      id,
      organizationId: "org-1",
      name,
      notes: null,
      priority: 0,
      enabled: true,
      createdAt: timestamp,
      updatedAt: timestamp,
    });

  db.store.configuration.push(
    {
      kind: "mttx.apple.passcode",
      policyId: "policy-1",
      scope: "device",
      data: {},
      hash: "hash-1",
    },
    {
      kind: "mttx.apple.restrictions",
      policyId: "policy-1",
      scope: "device",
      data: {},
      hash: "hash-2",
    },
  );

  return db;
};

const countingDb = (db: ReturnType<typeof makeDb>) => {
  const counted = { selects: 0 };

  const proxy = new Proxy(db, {
    get(target, property, receiver) {
      if (property === "select") {
        return (...args: Array<unknown>) => {
          counted.selects += 1;

          return target.select(...(args as []));
        };
      }

      return Reflect.get(target, property, receiver);
    },
  });

  return { db: proxy, counted };
};

const makeService = (db: ReturnType<typeof makeDb>) =>
  createEnterpriseService(
    makeTestEnterpriseConfig({
      db,
      schema,
      origin,
      // SAFETY: this test never reaches R2; the service only stores the binding.
      r2: makeTestR2(),
      // SAFETY: the fake only implements the auth methods this test exercises.
      auth: {
        requireUser: () => Effect.succeed({ user: db.store.account[0] }),
        requireStepUp: () => Effect.void,
      } as any,
      authSecret: "policy-summary-test-secret",
    }),
  );

describe("policy list summaries", () => {
  it("serves the same page from the summary cache until a write", async () => {
    const base = seed();
    const { db, counted } = countingDb(base);
    const service = makeService(db);

    const first = await runEffect(service.searchPolicies(request(headers), "org-1", { limit: 10 }));
    const afterFirst = counted.selects;

    const second = await runEffect(
      service.searchPolicies(request(headers), "org-1", { limit: 10 }),
    );
    const afterSecond = counted.selects;

    expect(second).toEqual(first);
    // Only the policy page and its total are read; the assignment graph,
    // group membership and declaration evidence are not expanded again.
    expect(afterSecond - afterFirst).toBeLessThan(afterFirst);
    expect(afterSecond - afterFirst).toBeLessThanOrEqual(3);

    // A dashboard write clears the tenant's entries before it runs.
    await runEffect(service.patchTenant(request(headers), "org-1", { name: "Renamed Acme" }));

    const third = await runEffect(service.searchPolicies(request(headers), "org-1", { limit: 10 }));

    expect(counted.selects - afterSecond).toBeGreaterThan(2);
    expect(third.policies.map((row) => row.configurationCount)).toEqual([2, 0, 0]);
  });
});

describe("PolicySummaryCache", () => {
  const row = (id: string) => ({
    id,
    name: id,
    priority: 0,
    enabled: true,
    createdAt: timestamp.toISOString(),
    updatedAt: timestamp.toISOString(),
  });

  it("keys by the exact tenant and policy page", () => {
    const cache = new PolicySummaryCache({ ttlMs: 10_000 });
    const now = new Date("2026-11-01T00:00:00Z");

    cache.set("org-1", ["policy-1", "policy-2"], [row("policy-1"), row("policy-2")], now);

    expect(cache.get("org-1", ["policy-1", "policy-2"], now)).toHaveLength(2);
    expect(cache.get("org-1", ["policy-2", "policy-1"], now)).toBeUndefined();
    expect(cache.get("org-1", ["policy-1"], now)).toBeUndefined();
    expect(cache.get("org-2", ["policy-1", "policy-2"], now)).toBeUndefined();
  });

  it("expires entries and drops every page for one tenant on invalidation", () => {
    const cache = new PolicySummaryCache({ ttlMs: 10_000 });
    const now = new Date("2026-11-01T00:00:00Z");

    cache.set("org-1", ["policy-1"], [row("policy-1")], now);
    cache.set("org-1", ["policy-2"], [row("policy-2")], now);
    cache.set("org-10", ["policy-1"], [row("policy-1")], now);

    cache.invalidate("org-1");

    expect(cache.get("org-1", ["policy-1"], now)).toBeUndefined();
    expect(cache.get("org-1", ["policy-2"], now)).toBeUndefined();
    expect(cache.get("org-10", ["policy-1"], now)).toHaveLength(1);
    expect(cache.get("org-10", ["policy-1"], new Date("2026-11-01T00:00:10Z"))).toBeUndefined();
  });
});
