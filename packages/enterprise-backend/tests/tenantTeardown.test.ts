import { Effect, Schema } from "effect";
import { R2 } from "@mattrax/enterprise-core";
import * as SqlError from "effect/sql/SqlError";
import { describe, expect, it } from "vitest";
import { EffectDrizzleQueryError } from "drizzle-orm/effect-core/errors";
import type { R2Bucket, TenantDeletionStep } from "@mattrax/enterprise-core";
import {
  deleteTenantObjects,
  teardownTenant,
  TenantTeardownInProgress,
  TenantTeardownStepFailed,
} from "../src/Tenant/tenantTeardown.ts";
import type {
  DeviceUnenrollSummary,
  TenantTeardownDependencies,
} from "../src/Tenant/tenantTeardown.ts";
import { makeDb, runEffect, runWithBucket, schema } from "./helpers.js";

const failureStep = (failure: TenantTeardownStepFailed | TenantTeardownInProgress | null) =>
  failure && "step" in failure ? failure.step : undefined;

const recordedSteps = (journal: { readonly steps: unknown }) => {
  // SAFETY: the teardown validates every journal entry it writes; the fake
  // database stores the same array it was given.
  return journal.steps as ReadonlyArray<TenantDeletionStep>;
};

const organization = {
  id: "org-1",
  name: "Acme",
  slug: "acme",
  logo: null,
  displayName: null,
  supportEmail: null,
  brandColor: null,
  metadata: null,
  stripeCustomerId: "cus_1",
  createdAt: new Date("2026-01-01T00:00:00Z"),
  updatedAt: new Date("2026-01-01T00:00:00Z"),
};

const teardownQuery = "insert into tenant_deletion (id, organization_id) values (?, ?)";

const mysqlDriverError = (errno: number, code: string, message: string) =>
  Object.assign(new Error(message), { code, errno, sqlMessage: message });

const drizzleSqlError = (reason: SqlError.SqlErrorReason) =>
  new EffectDrizzleQueryError({
    query: teardownQuery,
    params: undefined,
    cause: new SqlError.SqlError({ reason }),
  });

type FakeStorage = R2Bucket & {
  readonly objects: Map<string, string>;
  failNextDelete?: boolean;
};

const makeStorage = (entries: Record<string, string> = {}): FakeStorage => {
  const objects = new Map(Object.entries(entries));

  const storage: FakeStorage = {
    objects,
    put: async (key, value) => {
      objects.set(key, String(value));

      return {
        key,
        version: "1",
        size: 1,
        etag: "etag",
        httpEtag: "etag",
        uploaded: new Date(),
      };
    },
    get: async () => null,
    head: async () => null,
    delete: async (keys) => {
      if (storage.failNextDelete) {
        storage.failNextDelete = false;
        throw new Error("R2 unavailable");
      }

      for (const key of Schema.is(Schema.String)(keys) ? [keys] : keys) objects.delete(key);
    },
    list: async (options) => ({
      objects: [...objects.keys()].flatMap((key) =>
        !options?.prefix || key.startsWith(options.prefix)
          ? [
              {
                key,
                version: "1",
                size: 1,
                etag: "etag",
                httpEtag: "etag",
                uploaded: new Date(),
              },
            ]
          : [],
      ),
      truncated: false,
      delimitedPrefixes: [],
    }),
  };

  return storage;
};

const makeDeviceSummary = (
  overrides: Partial<DeviceUnenrollSummary> = {},
): DeviceUnenrollSummary => ({
  total: 2,
  contacted: 2,
  unreachable: [],
  ...overrides,
});

const makeDeps = (
  options: {
    readonly calls?: string[];
    readonly devices?: DeviceUnenrollSummary;
    readonly subscription?: "cancelled" | "at_period_end" | "none";
    readonly cancelError?: Error;
  } = {},
) => ({
  unenrollDevices: (organizationId: string) =>
    Effect.sync(() => {
      options.calls?.push(`devices:${organizationId}`);

      return options.devices ?? makeDeviceSummary();
    }),
  cancelSubscription: (target: { readonly id: string }) =>
    Effect.suspend(() => {
      options.calls?.push(`subscription:${target.id}`);

      if (options.cancelError) return Effect.fail(options.cancelError);

      return Effect.succeed(options.subscription ?? "cancelled");
    }),
});

const seed = (db: ReturnType<typeof makeDb>) => {
  db.store.organization.push({ ...organization });
};

describe("tenant teardown", () => {
  it("contacts devices, cancels billing and deletes only tenant-prefixed objects before the row", async () => {
    const db = makeDb();
    seed(db);

    const storage = makeStorage({
      "p/org-1/policy-1/file": "policy",
      "a/org-1/app-1/file": "app",
      "backups/org-1/2026-01-01T00-00-00-000Z.json": "{}",
      "p/org-2/policy-1/file": "other tenant",
    });

    const calls: string[] = [];
    let seenDuringSubscription: unknown;

    const result = await runWithBucket(
      teardownTenant(db, {
        organizationId: "org-1",
        actor: { id: "user-1", email: "owner@example.com" },
        deps: {
          unenrollDevices: makeDeps({ calls }).unenrollDevices,
          cancelSubscription: (target) =>
            Effect.sync(() => {
              calls.push(`subscription:${target.id}`);
              // The organization must still exist while billing is cancelled.
              seenDuringSubscription = db.store.organization.find(
                (row: { id: string }) => row.id === "org-1",
              );

              return "cancelled" as const;
            }),
        },
        now: () => new Date("2026-11-01T00:00:00Z"),
      }),
      storage,
    );

    expect(calls).toEqual(["devices:org-1", "subscription:org-1"]);
    expect(seenDuringSubscription).toBeDefined();
    expect(result).toMatchObject({
      subscription: "cancelled",
      objectsDeleted: 3,
      devices: { total: 2, contacted: 2 },
    });

    expect(db.store.organization).toHaveLength(0);
    expect([...storage.objects.keys()]).toEqual(["p/org-2/policy-1/file"]);

    const journal = db.store.tenant_deletion.at(0)!;
    expect(journal).toMatchObject({
      organizationId: "org-1",
      status: "completed",
      attempts: 1,
      lastError: null,
    });
    expect(recordedSteps(journal).map((step) => step.step)).toEqual([
      "devices",
      "subscription",
      "storage",
      "tenant",
    ]);
    expect(recordedSteps(journal).find((step) => step.step === "storage")?.count).toBe(3);
  });

  it("keeps the tenant and resumes after a storage failure", async () => {
    const db = makeDb();
    seed(db);

    const storage = makeStorage({ "backups/org-1/run.json": "{}" });
    storage.failNextDelete = true;

    const first = await runWithBucket(
      Effect.match(
        teardownTenant(db, {
          organizationId: "org-1",
          deps: makeDeps(),
        }),
        {
          onFailure: (error) => error,
          onSuccess: () => null,
        },
      ),
      storage,
    );

    expect(failureStep(first)).toBe("storage");
    // The tenant is not half-deleted: the row and journal stay for a retry.
    expect(db.store.organization).toHaveLength(1);
    expect(db.store.tenant_deletion.at(0)).toMatchObject({
      status: "failed",
      attempts: 1,
    });
    // Objects were not silently dropped from the index of work still to do.
    expect([...storage.objects.keys()]).toEqual(["backups/org-1/run.json"]);

    const second = await runWithBucket(
      teardownTenant(db, { organizationId: "org-1", deps: makeDeps() }),
      storage,
    );

    expect(second.objectsDeleted).toBe(1);
    expect(db.store.organization).toHaveLength(0);
    expect(db.store.tenant_deletion.at(0)).toMatchObject({
      status: "completed",
      attempts: 2,
      completedAt: expect.any(Date),
    });
  });

  it("keeps the original requester and records the actor of each attempt", async () => {
    const db = makeDb();
    seed(db);

    const storage = makeStorage({ "backups/org-1/run.json": "{}" });
    storage.failNextDelete = true;

    const first = await runWithBucket(
      Effect.match(
        teardownTenant(db, {
          organizationId: "org-1",
          actor: { id: "owner-a", email: "owner-a@example.test" },
          deps: makeDeps(),
          now: () => new Date("2026-11-01T00:00:00Z"),
        }),
        { onFailure: (error) => error, onSuccess: () => null },
      ),
      storage,
    );

    expect(failureStep(first)).toBe("storage");

    const firstJournal = db.store.tenant_deletion.at(0)!;
    expect(firstJournal).toMatchObject({
      status: "failed",
      attempts: 1,
      requestedByAccountId: "owner-a",
      requestedByEmail: "owner-a@example.test",
    });
    expect(
      recordedSteps(firstJournal).every(
        (step) => step.actorAccountId === "owner-a" && step.actorEmail === "owner-a@example.test",
      ),
    ).toBe(true);

    // A different authorised operator completes the retry.
    const second = await runWithBucket(
      teardownTenant(db, {
        organizationId: "org-1",
        actor: { id: "owner-b", email: "owner-b@example.test" },
        deps: makeDeps(),
        now: () => new Date("2026-11-01T01:00:00Z"),
      }),
      storage,
    );

    expect(second.objectsDeleted).toBe(1);

    const journal = db.store.tenant_deletion.at(0)!;
    // Origin attribution is immutable; every attempt keeps its own actor.
    expect(journal).toMatchObject({
      status: "completed",
      attempts: 2,
      requestedByAccountId: "owner-a",
      requestedByEmail: "owner-a@example.test",
    });

    const actors = recordedSteps(journal).map((step) => step.actorAccountId);
    expect(actors).toContain("owner-a");
    expect(actors).toContain("owner-b");
    expect(
      recordedSteps(journal).some(
        (step) =>
          step.step === "storage" &&
          step.status === "failed" &&
          step.actorAccountId === "owner-a",
      ),
    ).toBe(true);
  });

  it("reports unreachable devices without blocking the deletion", async () => {
    const db = makeDb();
    seed(db);
    const storage = makeStorage();

    const result = await runWithBucket(
      teardownTenant(db, {
        organizationId: "org-1",
        deps: makeDeps({
          devices: makeDeviceSummary({
            total: 3,
            contacted: 1,
            unreachable: [
              {
                id: "device-2",
                name: "MacBook",
                platform: "apple",
                reason: "The APNs push failed.",
              },
            ],
          }),
        }),
      }),
      storage,
    );

    expect(result.devices.unreachable).toHaveLength(1);
    expect(db.store.organization).toHaveLength(0);
    const journal = db.store.tenant_deletion.at(0)!;
    expect(recordedSteps(journal).find((step) => step.step === "devices")).toMatchObject({
      status: "skipped",
      count: 3,
    });
  });

  it("keeps the tenant when billing cannot be cancelled", async () => {
    const db = makeDb();
    seed(db);
    const storage = makeStorage();

    const failure = await runWithBucket(
      Effect.match(
        teardownTenant(db, {
          organizationId: "org-1",
          deps: makeDeps({ cancelError: new Error("Stripe unavailable") }),
        }),
        { onFailure: (error) => error, onSuccess: () => null },
      ),
      storage,
    );

    expect(failureStep(failure)).toBe("subscription");
    expect(db.store.organization).toHaveLength(1);
    expect(db.store.tenant_deletion.at(0)).toMatchObject({ status: "failed" });
  });

  it("is idempotent when the row is already gone", async () => {
    const db = makeDb();
    const storage = makeStorage();

    const result = await runWithBucket(
      teardownTenant(db, { organizationId: "org-missing", deps: makeDeps() }),
      storage,
    );

    expect(result.objectsDeleted).toBe(0);
    expect(db.store.tenant_deletion.at(0)).toMatchObject({
      organizationId: "org-missing",
      status: "completed",
    });
    expect(db.store.tenant_deletion.at(0)!.steps).toMatchObject([
      { step: "tenant", status: "skipped" },
    ]);
  });

  it("returns the recorded result when a completed deletion is replayed", async () => {
    const db = makeDb({
      tenant_deletion: [
        {
          id: "job-1",
          organizationId: "org-1",
          status: "completed",
          steps: [
            {
              step: "storage",
              status: "succeeded",
              detail: "Deleted 7 objects.",
              count: 7,
              at: "",
            },
            {
              step: "subscription",
              status: "succeeded",
              detail: "Subscription cancelled.",
              result: "cancelled",
              at: "",
            },
          ],
          attempts: 1,
          lastError: null,
          requestedByAccountId: null,
          requestedByEmail: null,
          createdAt: new Date(),
          updatedAt: new Date(),
          completedAt: new Date(),
        },
      ],
    });

    const result = await runWithBucket(
      teardownTenant(db, { organizationId: "org-1", deps: makeDeps() }),
      makeStorage(),
    );

    expect(result.objectsDeleted).toBe(7);
    expect(result.subscription).toBe("cancelled");
  });

  it("rejects a second attempt while another holds the lease", async () => {
    const db = makeDb();
    seed(db);

    const now = new Date("2026-11-01T00:00:00Z");
    db.store.tenant_deletion.push({
      id: "job-1",
      organizationId: "org-1",
      status: "pending",
      steps: [],
      attempts: 1,
      lastError: null,
      requestedByAccountId: null,
      requestedByEmail: null,
      createdAt: now,
      updatedAt: now,
      completedAt: null,
    });

    const calls: string[] = [];

    const failure = await runWithBucket(
      Effect.match(
        teardownTenant(db, {
          organizationId: "org-1",
          deps: makeDeps({ calls }),
          now: () => now,
        }),
        { onFailure: (error) => error, onSuccess: () => null },
      ),
      makeStorage(),
    );

    expect(failure).toBeInstanceOf(TenantTeardownInProgress);
    expect(failure).toMatchObject({ retryAfterSeconds: expect.any(Number) });
    // No side effect is repeated by the request that lost the claim.
    expect(calls).toEqual([]);
    expect(db.store.organization).toHaveLength(1);
    expect(db.store.tenant_deletion.at(0)).toMatchObject({ status: "pending", attempts: 1 });
  });

  it("reclaims a pending job once its lease has expired", async () => {
    const db = makeDb();
    seed(db);

    const now = new Date("2026-11-01T00:00:00Z");
    db.store.tenant_deletion.push({
      id: "job-1",
      organizationId: "org-1",
      status: "pending",
      steps: [],
      attempts: 1,
      lastError: null,
      requestedByAccountId: null,
      requestedByEmail: null,
      createdAt: new Date(now.getTime() - 60 * 60 * 1000),
      updatedAt: new Date(now.getTime() - 11 * 60 * 1000),
      completedAt: null,
    });

    const result = await runWithBucket(
      teardownTenant(db, {
        organizationId: "org-1",
        deps: makeDeps(),
        now: () => now,
      }),
      makeStorage(),
    );

    expect(result.subscription).toBe("cancelled");
    expect(db.store.organization).toHaveLength(0);
    expect(db.store.tenant_deletion.at(0)).toMatchObject({ status: "completed", attempts: 2 });
  });

  it("runs the side effects once when two deletions race", async () => {
    const db = makeDb();
    seed(db);

    const calls: string[] = [];
    let release: () => void = () => {};

    let started: () => void = () => {};

    const unenrollStarted = new Promise<void>((resolve) => {
      started = resolve;
    });

    const gate = new Promise<void>((resolve) => {
      release = resolve;
    });

    const deps: TenantTeardownDependencies = {
      unenrollDevices: () =>
        Effect.promise(async () => {
          calls.push("devices");
          started();
          await gate;

          return makeDeviceSummary();
        }),
      cancelSubscription: () =>
        Effect.sync(() => {
          calls.push("subscription");

          return "cancelled" as const;
        }),
    };

    const attempt = (background: boolean) =>
      Effect.match(
        Effect.gen(function* () {
          if (background) yield* Effect.promise(() => unenrollStarted);

          return yield* teardownTenant(db, { organizationId: "org-1", deps }).pipe(
            Effect.provideService(R2, R2.make(makeStorage())),
          );
        }),
        {
          onFailure: (error: TenantTeardownStepFailed | TenantTeardownInProgress) => error,
          onSuccess: () => null,
        },
      );

    const [first, second] = await runEffect(
      Effect.all(
        [
          attempt(false),
          Effect.gen(function* () {
            const outcome = yield* attempt(true);
            release();

            return outcome;
          }),
        ],
        { concurrency: 2 },
      ),
    );

    // Note: the shapes differ on success (null) and failure (the error).
    expect(first).toBeNull();
    expect(second).toBeInstanceOf(TenantTeardownInProgress);
    expect(calls).toEqual(["devices", "subscription"]);
    expect(db.store.organization).toHaveLength(0);
    expect(db.store.tenant_deletion).toHaveLength(1);
  });

  it("treats a duplicate insert as another attempt claiming the job", async () => {
    const db = makeDb();
    seed(db);

    const calls: string[] = [];

    const duplicate = drizzleSqlError(
      new SqlError.UniqueViolation({
        cause: mysqlDriverError(
          1062,
          "ER_DUP_ENTRY",
          "Duplicate entry 'org-1' for key 'tenant_deletion.tenant_deletion_organization_unique'",
        ),
        message:
          "Duplicate entry 'org-1' for key 'tenant_deletion.tenant_deletion_organization_unique'",
        operation: "insert",
        constraint: "tenant_deletion.tenant_deletion_organization_unique",
      }),
    );

    // Model the exact race: this attempt read before the winner committed, and
    // now loses the unique-index insert.
    const findFirst = db.query.tenantDeletion.findFirst;
    let reads = 0;
    db.query.tenantDeletion.findFirst = (input: any) => {
      reads++;

      return reads === 1 ? Effect.succeed(undefined) : findFirst(input);
    };

    const insert = db.insert;
    db.insert = ((table: any) => {
      if (table !== schema.tenantDeletion) return insert(table);

      return { values: () => Effect.fail(duplicate) };
    }) as typeof db.insert;

    const failure = await runWithBucket(
      Effect.match(teardownTenant(db, { organizationId: "org-1", deps: makeDeps({ calls }) }), {
        onFailure: (error) => error,
        onSuccess: () => null,
      }),
      makeStorage(),
    );

    expect(failure).toBeInstanceOf(TenantTeardownInProgress);
    expect(calls).toEqual([]);
    expect(db.store.organization).toHaveLength(1);
  });

  it.each([
    {
      name: "connection",
      error: () =>
        drizzleSqlError(
          new SqlError.ConnectionError({
            cause: mysqlDriverError(2003, "ECONNREFUSED", "connect ECONNREFUSED"),
            message: "connect ECONNREFUSED",
            operation: "insert",
          }),
        ),
    },
    {
      name: "deadlock",
      error: () =>
        drizzleSqlError(
          new SqlError.DeadlockError({
            cause: mysqlDriverError(1213, "ER_LOCK_DEADLOCK", "Deadlock found"),
            message: "Deadlock found",
            operation: "insert",
          }),
        ),
    },
    {
      name: "lock timeout",
      error: () =>
        drizzleSqlError(
          new SqlError.LockTimeoutError({
            cause: mysqlDriverError(1205, "ER_LOCK_WAIT_TIMEOUT", "Lock wait timeout"),
            message: "Lock wait timeout",
            operation: "insert",
          }),
        ),
    },
    {
      name: "non-unique constraint",
      error: () =>
        drizzleSqlError(
          new SqlError.ConstraintError({
            cause: mysqlDriverError(1452, "ER_NO_REFERENCED_ROW_2", "Constraint failed"),
            message: "Constraint failed",
            operation: "insert",
          }),
        ),
    },
    {
      name: "unique constraint on another table",
      error: () =>
        drizzleSqlError(
          new SqlError.UniqueViolation({
            cause: mysqlDriverError(1062, "ER_DUP_ENTRY", "Duplicate entry"),
            constraint: "organization.PRIMARY",
            operation: "insert",
          }),
        ),
    },
    {
      name: "unstructured driver duplicate",
      error: () =>
        new EffectDrizzleQueryError({
          query: teardownQuery,
          params: undefined,
          cause: mysqlDriverError(1062, "ER_DUP_ENTRY", "Duplicate entry"),
        }),
    },
  ])("propagates a Drizzle-wrapped $name claim failure", async ({ error }) => {
    const db = makeDb();
    seed(db);

    const calls: string[] = [];
    const insert = db.insert;
    db.insert = ((table: any) => {
      if (table !== schema.tenantDeletion) return insert(table);

      return { values: () => Effect.fail(error()) };
    }) as typeof db.insert;

    const failure = await runWithBucket(
      Effect.match(teardownTenant(db, { organizationId: "org-1", deps: makeDeps({ calls }) }), {
        onFailure: (error) => error,
        onSuccess: () => null,
      }),
      makeStorage(),
    );

    expect(failure).toBeInstanceOf(TenantTeardownStepFailed);
    expect(failureStep(failure as TenantTeardownStepFailed)).toBe("tenant");
    expect(calls).toEqual([]);
    expect(db.store.organization).toHaveLength(1);
    expect(db.store.tenant_deletion).toEqual([]);
  });
});

describe("tenant object deletion", () => {
  it("leaves other tenants' objects alone", async () => {
    const storage = makeStorage({
      "p/org-1/a": "1",
      "a/org-1/b": "1",
      "backups/org-1/c": "1",
      "handovers/org-1/d": "1",
      "p/org-10/d": "1",
    });

    expect(await runWithBucket(deleteTenantObjects("org-1"), storage)).toEqual({
      deleted: 4,
      complete: true,
    });
    expect([...storage.objects.keys()]).toEqual(["p/org-10/d"]);
  });
});
