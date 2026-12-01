import { Effect } from "effect";
import { describe, expect, it } from "vitest";
import type { BillingOperations, BillingUsage } from "@mattrax/enterprise-billing";
import { BackgroundDeliveryKeepAlive } from "@mattrax/mdm-core";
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

const makeContext = (
  options: {
    queue?: BackgroundDeliveryService;
    reportUsage?: BillingOperations["reportUsage"];
  } = {},
) => {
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
      authSecret: "background-cleanup-test-secret",
      backgroundDelivery: options.queue,
      // SAFETY: the handler only calls reportUsage; billing's other operations
      // are never reached by a device lifecycle mutation.
      billing: {
        reportUsage: options.reportUsage ?? (() => Effect.void),
      } as BillingOperations,
    }),
  );

  return { db, service };
};

describe("seat reporting after device mutations", () => {
  it("commits the delete before the usage report runs", async () => {
    const queue = makeQueue();
    const reports: Array<BillingUsage> = [];
    const { service } = makeContext({
      queue: queue.service,
      reportUsage: (usage) =>
        Effect.sync(() => {
          reports.push(usage);
        }),
    });

    await expect(runEffect(service.deleteDevices(request(headers), "org-1", []))).resolves.toEqual({
      status: "ok",
    });

    // The response does not wait for billing; the queue owns the snapshot.
    expect(reports).toEqual([]);
    expect(queue.jobs.map((job) => job.name)).toEqual(["billing.usage-report"]);

    await Effect.runPromise(queue.jobs[0]!.effect);

    expect(reports).toEqual([
      { organizationId: "org-1", deviceCount: 0, devicesUsed: 0, tenantCount: 1 },
    ]);
  });

  it("returns while the billing provider is unresponsive", async () => {
    const queue = makeQueue();
    const { service } = makeContext({
      queue: queue.service,
      reportUsage: () => Effect.never,
    });

    await expect(runEffect(service.deleteDevices(request(headers), "org-1", []))).resolves.toEqual({
      status: "ok",
    });
    expect(queue.jobs).toHaveLength(1);
  });

  it("registers detached work with the host keep-alive when no queue exists", async () => {
    const tracked: Array<Promise<unknown>> = [];
    let reported = 0;
    const { service } = makeContext({
      reportUsage: () =>
        Effect.sync(() => {
          reported += 1;
        }),
    });

    await expect(
      runEffect(
        service.deleteDevices(request(headers), "org-1", []).pipe(
          Effect.provideService(
            BackgroundDeliveryKeepAlive,
            BackgroundDeliveryKeepAlive.of({
              track: (work) => {
                tracked.push(work);
              },
            }),
          ),
        ),
      ),
    ).resolves.toEqual({ status: "ok" });

    expect(tracked).toHaveLength(1);
    await tracked[0];
    expect(reported).toBe(1);
  });

  it("detaches usage work when no background queue is configured", async () => {
    let reported = 0;
    const { service } = makeContext({
      reportUsage: () =>
        Effect.sync(() => {
          reported += 1;
        }),
    });

    await expect(runEffect(service.deleteDevices(request(headers), "org-1", []))).resolves.toEqual({
      status: "ok",
    });

    // The report runs outside the request; wait for the detached fiber without
    // making the mutation itself wait.
    await new Promise<void>((resolve) => {
      setTimeout(resolve, 0);
    });
    expect(reported).toBe(1);
  });
});
