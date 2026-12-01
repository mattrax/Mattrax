import { Effect } from "effect";
import { describe, expect, it } from "vitest";
import { createEnterpriseService, PolicyDeploymentResolutionCache } from "@mattrax/enterprise-api";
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
  db.store.policy.push({
    id: "policy-1",
    organizationId: "org-1",
    name: "Baseline",
    notes: null,
    priority: 0,
    enabled: true,
    createdAt: timestamp,
    updatedAt: timestamp,
  });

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
      } as any,
      authSecret: "policy-deployment-test-secret",
    }),
  );

describe("policy deployment reads", () => {
  it("does not load snapshot payloads for the deployment history", async () => {
    const db = seed();
    const service = makeService(db);
    const row = {
      id: "deployment-1",
      organizationId: "org-1",
      policyId: "policy-1",
      version: 1,
      createdByAccountId: "user-1",
      createdAt: timestamp,
    };

    // A history read that still selected the whole row would touch this
    // accessor; the projected columns must never read the snapshot.
    Object.defineProperty(row, "snapshot", {
      enumerable: true,
      get() {
        throw new Error("deployment history must not read the snapshot payload");
      },
    });
    db.store.policy_deployment.push(row);

    await expect(
      runEffect(service.listPolicyDeployments(request(headers), "org-1", "policy-1")),
    ).resolves.toEqual({
      deployments: [
        {
          id: "deployment-1",
          version: 1,
          createdAt: timestamp.toISOString(),
          createdByAccountId: "user-1",
        },
      ],
    });
  });

  it("serves another page of one deployment without repeating the fleet reads", async () => {
    const db = seed();
    db.store.policy_deployment.push({
      id: "deployment-1",
      organizationId: "org-1",
      policyId: "policy-1",
      version: 1,
      snapshot: {},
      createdByAccountId: "user-1",
      createdAt: timestamp,
    });

    const service = makeService(db);

    const first = await runEffect(
      service.getPolicyDeploymentDevices(request(headers), "org-1", "policy-1", "1", {
        limit: 25,
        offset: 0,
      }),
    );

    expect(first.counts.total).toBe(0);

    // A device appears behind the service's back. The cached resolution still
    // serves the first page without rebuilding the assignment graph; the
    // class-level TTL tests cover when a fresh resolution replaces it.
    db.store.device.push({
      id: "device-1",
      organizationId: "org-1",
      name: "MacBook",
      proto: "apple",
      status: "enrolled",
      serial: "SERIAL-1",
      assetTag: null,
      notes: null,
      model: null,
      dmIdentifier: null,
      enrolledAt: timestamp,
      lastSeenAt: timestamp,
    });
    db.store.device_apple.push({
      deviceId: "device-1",
      declarationMode: "ddm",
    });
    db.store.device_policy.push({
      policyId: "policy-1",
      deviceId: "device-1",
      mode: "include",
    });

    const second = await runEffect(
      service.getPolicyDeploymentDevices(request(headers), "org-1", "policy-1", "1", {
        limit: 25,
        offset: 0,
      }),
    );

    expect(second).toEqual(first);
    expect(second.counts.total).toBe(0);
  });
});

describe("PolicyDeploymentResolutionCache", () => {
  const resolution = {
    state: "no-devices" as const,
    counts: {
      total: 0,
      scoped: 0,
      delivered: 0,
      pending: 0,
      failed: 0,
      notApplicable: 0,
      untracked: 0,
      notInScope: 0,
    },
    devices: [],
  };

  it("reuses a resolution inside the TTL and drops it afterwards", () => {
    const cache = new PolicyDeploymentResolutionCache({ ttlMs: 10_000 });

    cache.set("deployment-1", resolution, new Date("2026-11-01T00:00:00Z"));

    expect(cache.get("deployment-1", new Date("2026-11-01T00:00:05Z"))).toBe(resolution);
    expect(cache.get("deployment-1", new Date("2026-11-01T00:00:10Z"))).toBeUndefined();
  });

  it("evicts the least recently used deployment", () => {
    const cache = new PolicyDeploymentResolutionCache({ maxEntries: 2 });
    const at = new Date("2026-11-01T00:00:00Z");

    cache.set("deployment-1", resolution, at);
    cache.set("deployment-2", resolution, at);
    expect(cache.get("deployment-1", new Date("2026-11-01T00:00:01Z"))).toBeDefined();
    cache.set("deployment-3", resolution, at);

    expect(cache.get("deployment-1", new Date("2026-11-01T00:00:02Z"))).toBeDefined();
    expect(cache.get("deployment-2", new Date("2026-11-01T00:00:02Z"))).toBeUndefined();
    expect(cache.get("deployment-3", new Date("2026-11-01T00:00:02Z"))).toBeDefined();
  });
});
