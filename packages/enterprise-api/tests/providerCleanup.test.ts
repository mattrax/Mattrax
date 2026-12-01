import { Effect } from "effect";
import { describe, expect, it } from "vitest";
import type { BillingOperations } from "@mattrax/enterprise-billing";
import type { BackgroundDeliveryService } from "@mattrax/mdm-core";
import { createEnterpriseService } from "@mattrax/enterprise-api";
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

const makeQueue = () => {
  const jobs: Array<{ name: string; effect: Effect.Effect<void, unknown> }> = [];

  const service: BackgroundDeliveryService = {
    enqueue: (name, effect) =>
      Effect.sync(() => {
        jobs.push({ name, effect });

        return true;
      }),
    workerCount: Effect.succeed(0),
  };

  return { service, jobs };
};

const makeContext = (options: {
  queue: BackgroundDeliveryService;
  renameTenant: BillingOperations["renameTenant"];
}) => {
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

  const auth = {
    requireUser: () => Effect.succeed({ user: db.store.account[0] }),
    requireStepUp: () => Effect.void,
  };

  const service = createEnterpriseService(
    makeTestEnterpriseConfig({
      db,
      schema,
      origin,
      // SAFETY: this test never reaches R2; the service only stores the binding.
      r2: makeTestR2(),
      // SAFETY: the fake only implements the auth methods this test exercises.
      auth: auth as any,
      authSecret: "provider-cleanup-test-secret",
      backgroundDelivery: options.queue,
      // SAFETY: the handler only calls renameTenant for this request.
      billing: {
        renameTenant: options.renameTenant,
      } as BillingOperations,
    }),
  );

  return { db, service };
};

describe("tenant rename provider cleanup", () => {
  it("commits the profile save before the billing customer rename", async () => {
    const queue = makeQueue();
    const renames: Array<{ tenantId: string; name: string }> = [];
    const { db, service } = makeContext({
      queue: queue.service,
      renameTenant: (input) =>
        Effect.sync(() => {
          renames.push(input as { tenantId: string; name: string });
        }),
    });

    await expect(
      runEffect(service.patchTenant(request(headers), "org-1", { name: "Renamed" })),
    ).resolves.toEqual({ status: "ok" });

    expect(db.store.organization[0]!.name).toBe("Renamed");
    expect(renames).toEqual([]);
    expect(queue.jobs.map((job) => job.name)).toEqual(["billing.tenant-rename"]);

    await Effect.runPromise(queue.jobs[0]!.effect);

    expect(renames).toEqual([{ tenantId: "org-1", name: "Renamed" }]);
  });

  it("returns while the billing provider is unresponsive", async () => {
    const queue = makeQueue();
    const { db, service } = makeContext({
      queue: queue.service,
      renameTenant: () => Effect.never,
    });

    await expect(
      runEffect(service.patchTenant(request(headers), "org-1", { name: "Renamed" })),
    ).resolves.toEqual({ status: "ok" });

    expect(db.store.organization[0]!.name).toBe("Renamed");
    expect(queue.jobs).toHaveLength(1);
  });
});
