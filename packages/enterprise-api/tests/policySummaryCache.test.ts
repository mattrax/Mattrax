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
    const db = seed();
    const service = makeService(db);

    const first = await runEffect(service.searchPolicies(request(headers), "org-1", { limit: 10 }));

    expect(first.policies.map((row) => row.configurationCount)).toEqual([2, 0, 0]);

    // Change the stored configuration behind the service's back. A cached
    // page must keep the counts it already resolved instead of expanding the
    // assignment graph again.
    db.store.configuration.push({
      kind: "mttx.apple.restrictions",
      policyId: "policy-1",
      scope: "device",
      data: {},
      hash: "hash-3",
    });

    const cached = await runEffect(
      service.searchPolicies(request(headers), "org-1", { limit: 10 }),
    );

    expect(cached).toEqual(first);

    // A dashboard write clears the tenant's entries before it runs, so the
    // next list recomputes and sees the new configuration.
    await runEffect(service.patchTenant(request(headers), "org-1", { name: "Renamed Acme" }));

    const refreshed = await runEffect(
      service.searchPolicies(request(headers), "org-1", { limit: 10 }),
    );

    expect(refreshed.policies.map((row) => row.configurationCount)).toEqual([3, 0, 0]);
  });
});

describe("PolicySummaryCache", () => {
  const row = (id: string) => ({
    id,
    name: id,
    notes: null,
    priority: 0,
    enabled: true,
    createdAt: timestamp.toISOString(),
    updatedAt: timestamp.toISOString(),
    configurationCount: 0,
    userConfigurationCount: 0,
    scopedDeviceCount: 0,
    scopedUserCount: 0,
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
