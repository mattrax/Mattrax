import { Effect, Schema } from "effect";
import { describe, expect, it } from "vitest";
import { R2 } from "@mattrax/enterprise-core";
import type { R2Bucket } from "@mattrax/enterprise-core";
import { readArtifact } from "../src/Tenant/artifact.ts";
import { enqueueTenantBackup, runTenantBackupJob } from "../src/Tenant/backup.ts";
import {
  enqueueTenantJob,
  runTenantJob,
  runTenantJobSweep,
  TENANT_JOB_MAX_ATTEMPTS,
} from "../src/Tenant/jobs.ts";
import { parseTenantRestoreBundle } from "../src/Tenant/tenantRestore.ts";
import {
  initialRestoreCursor,
  runRestoreStep,
} from "../src/Tenant/tenantRestoreApply.ts";
import { makeDb, makeOrganization, runEffect } from "./helpers.js";

const at = new Date("2026-12-01T00:00:00.000Z");

const makeStorage = () => {
  const objects = new Map<string, string>();
  let puts = 0;
  let failAt: number | null = null;

  const bucket: R2Bucket = {
    put: async (key, value) => {
      puts++;

      if (failAt !== null && puts >= failAt) {
        failAt = null;
        throw new Error("R2 part upload failed");
      }

      objects.set(key, String(value));

      return {
        key,
        version: "1",
        size: String(value).length,
        etag: "etag",
        httpEtag: "etag",
        uploaded: at,
      };
    },
    get: async (key) => {
      const body = objects.get(key);

      if (body === undefined) return null;

      return {
        key,
        version: "1",
        size: body.length,
        etag: "etag",
        httpEtag: "etag",
        uploaded: at,
        body: new ReadableStream(),
        bodyUsed: false,
        text: async () => body,
        arrayBuffer: async () => new TextEncoder().encode(body).buffer,
        json: async () => JSON.parse(body),
        blob: async () => new Blob([body]),
      };
    },
    head: async () => null,
    delete: async (keys) => {
      for (const key of Schema.is(Schema.String)(keys) ? [keys] : keys) objects.delete(key);
    },
    list: async () => ({ objects: [], truncated: false, delimitedPrefixes: [] }),
  };

  return {
    bucket,
    objects,
    failNextPutAfter: (count: number) => {
      failAt = puts + count;
    },
  };
};

const makeContext = () => {
  const db = makeDb();
  const organization = makeOrganization({ id: "org-1", name: "Acme", slug: "acme" });
  db.store.organization.push(organization);
  db.store.account.push({
    id: "user-1",
    name: "Owner",
    email: "owner@example.com",
    emailVerified: true,
    image: null,
    disabled: false,
    totpEnabled: false,
    authRevision: "rev-1",
    createdAt: at,
    updatedAt: at,
  });
  db.store.member.push({
    id: "member-1",
    organizationId: "org-1",
    accountId: "user-1",
    role: "owner",
    createdAt: at,
    updatedAt: at,
  });
  db.store.device.push({
    id: "device-1",
    organizationId: "org-1",
    proto: "apple",
    status: "enrolled",
    name: "Laptop",
    serial: "SERIAL-1",
    createdAt: at,
    updatedAt: at,
    enrolledAt: at,
    lastSeenAt: at,
  });

  const storage = makeStorage();

  return { db, organization, storage };
};

const withStorage = <A, E>(effect: Effect.Effect<A, E, R2>, storage: ReturnType<typeof makeStorage>) =>
  runEffect(effect.pipe(Effect.provideService(R2, R2.make(storage.bucket))));

describe("tenant job lifecycle", () => {
  it("moves a queued job through running to succeeded", async () => {
    const { db } = makeContext();
    const job = await runEffect(
      enqueueTenantJob(db, {
        organizationId: "org-1",
        kind: "export",
        requestedByAccountId: "user-1",
        now: at,
      }),
    );

    expect(job.status).toBe("queued");

    const result = await runEffect(
      runTenantJob(db, job.id, {
        now: at,
        handlers: {
          export: () => Effect.succeed({ artifactKey: "jobs/org-1/out.json", bytes: 12 }),
        },
      }),
    );

    expect(result?.status).toBe("succeeded");
    expect(db.store.tenant_job[0]).toMatchObject({
      status: "succeeded",
      attempts: 1,
      result: { artifactKey: "jobs/org-1/out.json", bytes: 12 },
    });
    expect(db.store.audit_log.map((row: any) => row.action)).toContain("tenant.export_succeeded");
    expect(db.store.audit_log.map((row: any) => row.action)).toContain("tenant.export_started");
  });

  it("retries a failed attempt with backoff and resumes the same cursor", async () => {
    const { db } = makeContext();
    const job = await runEffect(
      enqueueTenantJob(db, { organizationId: "org-1", kind: "export", now: at }),
    );

    await runEffect(
      runTenantJob(db, job.id, {
        now: at,
        handlers: {
          export: () => Effect.fail(new Error("upstream unavailable owner@example.com")),
        },
      }),
    );

    const failed = db.store.tenant_job[0];
    expect(failed).toMatchObject({ status: "queued", attempts: 1 });
    expect(String(failed.lastError)).toContain("upstream unavailable");
    expect(String(failed.lastError)).not.toContain("owner@example.com");
    expect(new Date(failed.nextAttemptAt).getTime()).toBeGreaterThan(at.getTime());

    // The sweep only claims a job whose next attempt is due.
    const early = await runEffect(
      runTenantJobSweep(db, {
        now: new Date(at.getTime() + 1_000),
        handlers: {
          export: () => Effect.succeed({ artifactKey: "jobs/org-1/out.json" }),
        },
      }),
    );
    expect(early.claimed).toBe(0);

    const due = await runEffect(
      runTenantJobSweep(db, {
        now: new Date(at.getTime() + 60 * 60 * 1000),
        handlers: {
          export: () => Effect.succeed({ artifactKey: "jobs/org-1/out.json" }),
        },
      }),
    );
    expect(due.claimed).toBe(1);
    expect(due.succeeded).toBe(1);
    expect(db.store.tenant_job[0]).toMatchObject({ status: "succeeded", attempts: 2 });
  });

  it("fails terminally after the bounded attempts", async () => {
    const { db } = makeContext();
    const job = await runEffect(
      enqueueTenantJob(db, { organizationId: "org-1", kind: "export", now: at }),
    );

    for (let attempt = 0; attempt < TENANT_JOB_MAX_ATTEMPTS; attempt++)
      await runEffect(
        runTenantJob(db, job.id, {
          now: new Date(at.getTime() + attempt * 2 * 60 * 60 * 1000),
          handlers: { export: () => Effect.fail(new Error("still broken")) },
        }),
      );

    expect(db.store.tenant_job[0]).toMatchObject({
      status: "failed",
      attempts: TENANT_JOB_MAX_ATTEMPTS,
    });
    expect(db.store.audit_log.map((row: any) => row.action)).toContain("tenant.export_failed");
  });

  it("requeues a stale running job from the sweep", async () => {
    const { db } = makeContext();
    const job = await runEffect(
      enqueueTenantJob(db, { organizationId: "org-1", kind: "export", now: at }),
    );

    db.store.tenant_job[0] = {
      ...db.store.tenant_job[0],
      status: "running",
      attempts: 1,
      startedAt: at,
      updatedAt: new Date(at.getTime() - 60 * 60 * 1000),
    };

    const result = await runEffect(
      runTenantJobSweep(db, {
        now: at,
        staleAfterMs: 60_000,
        handlers: {
          export: () => Effect.succeed({ artifactKey: "jobs/org-1/out.json" }),
        },
      }),
    );

    expect(result.recovered).toBe(1);
    expect(result.retried).toBe(1);
    expect(db.store.tenant_job[0]).toMatchObject({ id: job.id, status: "succeeded" });
  });
});

describe("chunked backup job", () => {
  it("resumes after a failed part and writes a decodable artifact", async () => {
    const { db, storage } = makeContext();
    const queued = await withStorage(enqueueTenantBackup(db, "org-1", "manual", { now: at }), storage);

    storage.failNextPutAfter(2);

    const first = await withStorage(
      runTenantJob(db, queued.jobId, {
        now: at,
        handlers: { backup: (job) => runTenantBackupJob(db, job, at) },
      }),
      storage,
    );

    expect(first?.status).toBe("queued");
    const cursor = db.store.tenant_job[0].cursor as any;
    expect(cursor.state.export.parts).toBeGreaterThan(0);

    const second = await withStorage(
      runTenantJob(db, queued.jobId, {
        now: new Date(at.getTime() + 5 * 60 * 1000),
        handlers: { backup: (job) => runTenantBackupJob(db, job, at) },
      }),
      storage,
    );

    expect(second?.status).toBe("succeeded");

    const artifactKey = db.store.tenant_job[0].artifactKey as string;
    const artifact = await runEffect(readArtifact(R2.make(storage.bucket), artifactKey));
    const bundle = JSON.parse(artifact.text);

    expect(bundle.version).toBe(1);
    expect(bundle.tenant.name).toBe("Acme");
    expect(db.store.backup_run[0]).toMatchObject({ status: "succeeded", r2Key: artifactKey });
  });
});

describe("chunked restore steps", () => {
  const bundleInput = {
    version: 1,
    exportedAt: at.toISOString(),
    tenant: { name: "Acme", slug: "acme" },
    members: [],
    groups: [
      {
        key: "group-1",
        name: "All devices",
        policyKeys: ["policy-1"],
        devices: [{ key: "device-1", name: "Laptop", serial: "SERIAL-1" }],
      },
    ],
    policies: [
      { key: "policy-1", name: "Baseline", configurations: {} },
      { key: "policy-2", name: "Second", configurations: {} },
    ],
    applications: [],
    preRegistrations: [],
    scepCertificates: [],
    auditLog: [],
  };

  it("advances a cursor per phase and resumes without duplicating committed rows", async () => {
    const { db, organization } = makeContext();
    const bundle = await runEffect(parseTenantRestoreBundle(JSON.stringify(bundleInput)));
    const context = {
      organization,
      bundle,
      actor: { accountId: "user-1", email: "owner@example.com" },
      timestamp: at,
      seed: "job-seed",
    };

    let cursor = initialRestoreCursor();
    const phases: string[] = [];

    // Simulate a crash after the policies and groups phases committed.
    for (;;) {
      const step = await runEffect(db.transaction((tx) => runRestoreStep(tx, context, cursor)));
      cursor = step.cursor;
      phases.push(cursor.phase);

      if (cursor.phase === "directoryUsers") break;
    }

    expect(phases).toContain("policies");
    expect(phases).toContain("groups");
    expect(db.store.policy).toHaveLength(2);
    expect(db.store.enterprise_group).toHaveLength(1);

    // A fresh runner resumes from the persisted cursor.
    for (;;) {
      const step = await runEffect(db.transaction((tx) => runRestoreStep(tx, context, cursor)));
      cursor = step.cursor;
      if (step.done) break;
    }

    expect(db.store.policy).toHaveLength(2);
    expect(db.store.enterprise_group).toHaveLength(1);
    expect(db.store.group_device).toHaveLength(1);
    expect(cursor.phase).toBe("done");
  });

  it("rolls a chunk back when its transaction fails and succeeds on replay", async () => {
    const { db, organization } = makeContext();
    const bundle = await runEffect(parseTenantRestoreBundle(JSON.stringify(bundleInput)));
    const context = {
      organization,
      bundle,
      actor: { accountId: "user-1", email: "owner@example.com" },
      timestamp: at,
      seed: "job-seed-2",
    };

    // Move to the groups phase.
    let cursor = initialRestoreCursor();
    while (cursor.phase !== "groups") {
      const step = await runEffect(db.transaction((tx) => runRestoreStep(tx, context, cursor)));
      cursor = step.cursor;
    }

    db.failNextWrite("insert", "enterprise_group");

    await expect(
      runEffect(db.transaction((tx) => runRestoreStep(tx, context, cursor))),
    ).rejects.toThrow();

    expect(db.store.enterprise_group ?? []).toHaveLength(0);

    const retried = await runEffect(db.transaction((tx) => runRestoreStep(tx, context, cursor)));
    expect(retried.cursor.phase).toBe("directoryUsers");
    expect(db.store.enterprise_group).toHaveLength(1);
    expect(db.store.group_policy).toHaveLength(1);
  });
});
