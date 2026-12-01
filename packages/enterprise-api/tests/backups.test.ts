import { Effect, Schema } from "effect";
import { describe, expect, it } from "vitest";
import { R2 } from "@mattrax/enterprise-core";
import type { R2Bucket } from "@mattrax/enterprise-core";
import {
  EnterpriseBadRequest,
  EnterpriseNotFound,
  EnterprisePermissionDenied,
  EnterpriseUnauthorized,
} from "@mattrax/enterprise-domain";
import {
  runScheduledBackups,
  runTenantBackup,
  pruneBackups,
  listTenantBackups,
  backupObjectKey,
  describeBackupError,
  readArtifact,
} from "@mattrax/enterprise-backend";
import { createEnterpriseService } from "@mattrax/enterprise-api";
import {
  makeDb,
  makeTestR2,
  request,
  runEffect,
  schema,
  makeTestEnterpriseConfig,
} from "./helpers.js";

const origin = "https://enterprise.test";

const headers = { cookie: "mattrax_session=test" };

const DAY = 24 * 60 * 60 * 1000;

/** The physical table a fake insert targets, for statement-count assertions. */
const drizzleTableName = (table: any): string | undefined => {
  const symbol = Object.getOwnPropertySymbols(table).find(
    (candidate) => candidate.description === "drizzle:Name",
  );

  return symbol ? table[symbol] : undefined;
};

const now = new Date("2026-11-11T03:17:00.000Z");

type R2PutValue = Parameters<R2Bucket["put"]>[1];

/**
 * The fake bucket, plus the controls and observation points tests need. The
 * mapped type drops `readonly` because one test swaps `put` to fail a tenant.
 */
type FakeStorage = { -readonly [Key in keyof R2Bucket]: R2Bucket[Key] } & {
  readonly objects: Map<string, string>;
  readonly deleted: string[];
  failNextPut(): void;
};

const makeStorage = (): FakeStorage => {
  const objects = new Map<string, string>();
  const deleted: string[] = [];
  let failPuts = false;

  const storage: FakeStorage = {
    objects,
    deleted,
    failNextPut() {
      failPuts = true;
    },
    put: async (key: string, value: R2PutValue) => {
      if (failPuts) {
        failPuts = false;
        throw new Error("R2 unavailable");
      }

      objects.set(key, String(value));

      return {
        key,
        version: "1",
        size: String(value).length,
        etag: "etag",
        httpEtag: "etag",
        uploaded: now,
      };
    },
    get: async (key: string) => {
      const body = objects.get(key);

      if (body === undefined) return null;

      return {
        key,
        version: "1",
        size: body.length,
        etag: "etag",
        httpEtag: "etag",
        uploaded: now,
        body: new ReadableStream(),
        bodyUsed: false,
        text: async () => body,
        arrayBuffer: async () => new TextEncoder().encode(body).buffer,
        json: async () => JSON.parse(body),
        blob: async () => new Blob([body]),
      };
    },
    head: async () => null,
    delete: async (keys: string | ReadonlyArray<string>) => {
      for (const key of Schema.is(Schema.String)(keys) ? [keys] : keys) {
        deleted.push(key);
        objects.delete(key);
      }
    },
    list: async () => ({ objects: [], truncated: false, delimitedPrefixes: [] }),
  };

  return storage;
};

/** Run a storage-backed helper with the same fake the service receives. */
const runWithStorage = <A, E>(effect: Effect.Effect<A, E, R2>, storage: R2Bucket) =>
  runEffect(effect.pipe(Effect.provideService(R2, R2.make(storage))));

const makeContext = (role = "owner") => {
  const db = makeDb();
  const timestamp = new Date();
  db.store.account.push({
    id: "user-1",
    name: "Owner",
    email: "owner@example.com",
    emailVerified: true,
    image: null,
    disabled: false,
    totpEnabled: false,
    authRevision: "rev-1",
    createdAt: timestamp,
    updatedAt: timestamp,
  });
  db.store.organization.push({
    id: "org-1",
    name: "Acme",
    slug: "acme",
    logo: null,
    displayName: "Acme Corp",
    supportEmail: null,
    brandColor: null,
    metadata: null,
    stripeCustomerId: null,
    createdAt: timestamp,
    updatedAt: timestamp,
  });
  db.store.member.push({
    id: "member-1",
    organizationId: "org-1",
    accountId: "user-1",
    role,
    createdAt: timestamp,
    updatedAt: timestamp,
  });
  const storage = makeStorage();

  const auth = {
    requireUser: (input: any) => {
      const inputHeaders =
        input instanceof Request ? Object.fromEntries(input.headers) : input.headers;

      return inputHeaders.cookie
        ? Effect.succeed({ user: db.store.account[0] })
        : Effect.fail(new EnterpriseUnauthorized({ message: "Unauthenticated" }));
    },
    listApiTokens: () => Effect.succeed({ tokens: [] }),
    createApiToken: () => Effect.die("not used"),
    revokeApiToken: () => Effect.succeed({ status: "ok" }),
    requestEmailChange: () => Effect.succeed({ status: "ok" }),
    requireStepUp: () => Effect.void,
    verifyEmailChange: () => Effect.succeed({ status: "ok" }),
  };

  const service = createEnterpriseService(
    makeTestEnterpriseConfig({
      // SAFETY: the in-memory fake implements the query/insert/update surface the
      // service uses at runtime, but not the full `Db` service type.
      db,
      schema,
      origin,
      r2: makeTestR2(storage),
      // SAFETY: the fake only implements the auth methods these tests exercise.
      auth: auth as any,
      authSecret: "backup-test-secret",
    }),
  );

  return { db, service, storage };
};

describe("tenant backup runs", () => {
  it("writes the export bundle to a deterministic tenant-scoped key and records success", async () => {
    const { db, storage } = makeContext();

    const result = await runWithStorage(
      runTenantBackup(db, "org-1", "manual", {
        now,
        actor: { accountId: "user-1", email: "owner@example.com" },
      }),
      storage,
    );

    expect(result.status).toBe("succeeded");
    expect(result.r2Key).toBe(backupObjectKey("org-1", now, result.id));
    expect(result.r2Key).toContain("backups/org-1/2026-11-11T03-17-00-000Z-");
    expect(result.sizeBytes).toBeGreaterThan(0);

    const artifact = await runEffect(readArtifact(R2.make(storage), result.r2Key!));
    const body = artifact.text;
    const bundle = JSON.parse(body);
    expect(bundle.version).toBe(1);
    expect(bundle.tenant.name).toBe("Acme");
    expect(bundle.members).toHaveLength(1);
    // The bundle must never carry auth material.
    expect(body).not.toContain("password");
    expect(body).not.toContain("tokenHash");

    expect(db.store.backup_run).toHaveLength(1);
    expect(db.store.backup_run[0]).toMatchObject({
      organizationId: "org-1",
      status: "succeeded",
      trigger: "manual",
      retention: "default",
      r2Key: result.r2Key,
    });
    expect(db.store.audit_log.map((row: any) => row.action)).toContain("backup.succeeded");
  });

  it("records a failed run instead of throwing when the upload fails", async () => {
    const { db, storage } = makeContext();
    storage.failNextPut();

    const result = await runWithStorage(
      runTenantBackup(db, "org-1", "scheduled", { now }),
      storage,
    );

    expect(result.status).toBe("failed");
    expect(result.r2Key).toBeNull();
    expect(result.error).toContain("R2 unavailable");
    expect(db.store.backup_run[0]).toMatchObject({
      status: "failed",
      error: expect.stringContaining("R2 unavailable"),
    });
    expect(db.store.audit_log.map((row: any) => row.action)).toContain("backup.failed");
  });

  it("redacts emails and opaque tokens from recorded failures", () => {
    const described = describeBackupError(
      new Error(`upstream rejected owner@example.com token ${"a".repeat(48)}`),
    );

    expect(described).not.toContain("owner@example.com");
    expect(described).not.toContain("a".repeat(48));
    expect(described).toContain("[email]");
    expect(described.length).toBeLessThanOrEqual(500);
  });

  it("scopes run listings to one tenant", async () => {
    const { db, storage } = makeContext();
    db.store.organization.push({
      id: "org-2",
      name: "Other",
      slug: "other",
      createdAt: new Date(),
      updatedAt: new Date(),
    });
    await runWithStorage(runTenantBackup(db, "org-1", "manual", { now }), storage);
    await runWithStorage(
      runTenantBackup(db, "org-2", "manual", {
        now: new Date(now.getTime() + 1_000),
      }),
      storage,
    );

    const first = await runEffect(listTenantBackups(db, "org-1"));
    const second = await runEffect(listTenantBackups(db, "org-2"));
    expect(first).toHaveLength(1);
    expect(second).toHaveLength(1);
    expect(first[0].startedAt).not.toEqual(second[0].startedAt);
  });
});

describe("backup retention", () => {
  it("deletes R2 objects and rows older than the window but keeps pinned runs", async () => {
    const { db, storage } = makeContext();
    const old = new Date(now.getTime() - 31 * DAY);
    const recent = new Date(now.getTime() - 2 * DAY);
    const oldKey = backupObjectKey("org-1", old);
    const pinnedKey = backupObjectKey("org-1", new Date(now.getTime() - 60 * DAY));
    const recentKey = backupObjectKey("org-1", recent);
    storage.objects.set(oldKey, "old");
    storage.objects.set(pinnedKey, "pinned");
    storage.objects.set(recentKey, "recent");
    db.store.backup_run.push(
      {
        id: "old",
        organizationId: "org-1",
        status: "succeeded",
        r2Key: oldKey,
        sizeBytes: 3,
        startedAt: old,
        completedAt: old,
        error: null,
        trigger: "scheduled",
        retention: "default",
      },
      {
        id: "pinned",
        organizationId: "org-1",
        status: "succeeded",
        r2Key: pinnedKey,
        sizeBytes: 6,
        startedAt: new Date(now.getTime() - 60 * DAY),
        completedAt: old,
        error: null,
        trigger: "manual",
        retention: "pinned",
      },
      {
        id: "recent",
        organizationId: "org-1",
        status: "succeeded",
        r2Key: recentKey,
        sizeBytes: 6,
        startedAt: recent,
        completedAt: recent,
        error: null,
        trigger: "scheduled",
        retention: "default",
      },
    );

    const pruned = await runWithStorage(pruneBackups(db, { now, retentionDays: 30 }), storage);

    expect(pruned).toEqual({ runsDeleted: 1, objectsDeleted: 1 });
    expect(storage.objects.has(oldKey)).toBe(false);
    expect(storage.objects.has(pinnedKey)).toBe(true);
    expect(storage.objects.has(recentKey)).toBe(true);
    expect(db.store.backup_run.map((row: any) => row.id).sort()).toEqual(["pinned", "recent"]);
  });

  it("does nothing when retention is disabled", async () => {
    const { db, storage } = makeContext();
    db.store.backup_run.push({
      id: "old",
      organizationId: "org-1",
      status: "succeeded",
      r2Key: "backups/org-1/old.json",
      sizeBytes: 1,
      startedAt: new Date(now.getTime() - 365 * DAY),
      completedAt: now,
      error: null,
      trigger: "scheduled",
      retention: "default",
    });

    const pruned = await runWithStorage(pruneBackups(db, { now, retentionDays: 0 }), storage);

    expect(pruned).toEqual({ runsDeleted: 0, objectsDeleted: 0 });
    expect(db.store.backup_run).toHaveLength(1);
  });
});

describe("scheduled backup sweep", () => {
  it("backs up every tenant, isolates failures and applies retention", async () => {
    const { db, storage } = makeContext();
    db.store.organization.push({
      id: "org-2",
      name: "Other",
      slug: "other",
      createdAt: new Date(),
      updatedAt: new Date(),
    });
    // Make org-2 fail without affecting org-1.
    const originalPut = storage.put;
    storage.put = async (key: string, value: R2PutValue) => {
      if (key.startsWith("backups/org-2/")) throw new Error("tenant storage broken");

      return originalPut(key, value);
    };

    const result = await runEffect(
      runScheduledBackups(db, { now, concurrency: 2, retentionDays: 30 }).pipe(
        Effect.provideService(R2, R2.make(storage)),
      ),
    );

    expect(result).toEqual({
      tenants: 2,
      succeeded: 1,
      failed: 1,
      skipped: 1,
      purgedRuns: 0,
      purgedObjects: 0,
    });
    expect(db.store.backup_run.map((row: any) => row.status).sort()).toEqual([
      "failed",
      "succeeded",
    ]);
    const keys = [...storage.objects.keys()];
    expect(keys.some((key) => key.includes("backups/org-1/2026-11-11T03-17-00-000Z-"))).toBe(true);
    // A chunked artifact writes one or more parts plus its manifest.
    expect(keys.filter((key) => key.includes("backups/org-1/")).length).toBeGreaterThan(1);
    expect(keys.some((key) => key.includes("backups/org-2/"))).toBe(false);
  });
});

describe("backup API", () => {
  it("allows an owner to run and download a backup", async () => {
    const { service } = makeContext();
    const run = await runEffect(service.runTenantBackup(request(headers), "org-1"));
    expect(run.jobId).toBeTruthy();

    const job = await runEffect(
      service.getTenantJob(request(headers), "org-1", run.jobId!),
    );
    expect(job.status).toBe("succeeded");

    const list = await runEffect(service.listTenantBackups(request(headers), "org-1"));
    expect(list.backups[0]?.status).toBe("succeeded");
    expect(list.backups).toHaveLength(1);
    expect(list.backups[0].id).toBe(run.id);

    const download = await runEffect(
      service.downloadTenantBackup(request(headers), "org-1", run.id),
    );

    expect(download.filename).toMatch(/^tenant-acme-backup-\d{4}-\d{2}-\d{2}\.json$/);
    expect(JSON.parse(download.content).tenant.slug).toBe("acme");
  });

  it("queues an export job, reports its progress and serves the artifact", async () => {
    const { service } = makeContext();

    const started = await runEffect(service.exportTenant(request(headers), "org-1", {}));
    expect(started.jobId).toBeTruthy();
    expect(started.kind).toBe("export");

    const job = await runEffect(
      service.getTenantJob(request(headers), "org-1", started.jobId),
    );
    expect(job.status).toBe("succeeded");
    expect(job.progress?.total).toBeGreaterThan(0);

    const jobs = await runEffect(service.listTenantJobs(request(headers), "org-1", {}));
    expect(jobs.jobs.map((row) => row.id)).toContain(started.jobId);

    const artifact = await runEffect(
      service.downloadTenantJobArtifact(request(headers), "org-1", started.jobId),
    );
    expect(artifact.filename).toMatch(/^tenant-acme-\d{4}-\d{2}-\d{2}\.json$/);
    expect(JSON.parse(artifact.content).tenant.slug).toBe("acme");
  });

  it("restores an uploaded backup bundle and reports the pre-restore snapshot", async () => {
    const { service } = makeContext();
    const run = await runEffect(service.runTenantBackup(request(headers), "org-1"));
    const download = await runEffect(
      service.downloadTenantBackup(request(headers), "org-1", run.id),
    );
    const bundle = JSON.parse(download.content);

    const started = await runEffect(
      service.restoreTenantBackupFromUpload(request(headers), "org-1", {
        confirm: "acme",
        bundle,
      }),
    );
    const job = await runEffect(
      service.getTenantJob(request(headers), "org-1", started.jobId),
    );

    expect(job.status).toBe("succeeded");

    const result = job.result as any;
    expect(result).not.toHaveProperty("backupId");
    expect(result.preRestoreBackupId).toBeTruthy();
    expect(result.counts.groups).toBe(bundle.groups.length);
    expect(result.counts.policies).toBe(bundle.policies.length);
  });

  it("restores a multi-row bundle with one insert per table", async () => {
    const { db, service } = makeContext();
    const timestamp = new Date();

    for (const index of [1, 2, 3]) {
      db.store.policy.push({
        id: `policy-${index}`,
        organizationId: "org-1",
        name: `Policy ${index}`,
        notes: null,
        enabled: true,
        priority: 0,
        createdAt: timestamp,
        updatedAt: timestamp,
      });
      db.store.enterprise_group.push({
        id: `group-${index}`,
        organizationId: "org-1",
        name: `Group ${index}`,
        notes: null,
        kind: "manual",
        rules: null,
        createdAt: timestamp,
        updatedAt: timestamp,
      });
    }

    const run = await runEffect(service.runTenantBackup(request(headers), "org-1"));
    const download = await runEffect(
      service.downloadTenantBackup(request(headers), "org-1", run.id),
    );
    const bundle = JSON.parse(download.content);

    const insert = db.insert.bind(db);
    const statements: Array<string | undefined> = [];
    db.insert = ((table: any) => {
      statements.push(drizzleTableName(table));

      return insert(table);
    }) as typeof db.insert;

    const started = await runEffect(
      service.restoreTenantBackupFromUpload(request(headers), "org-1", {
        confirm: "acme",
        bundle,
      }),
    );
    const job = await runEffect(
      service.getTenantJob(request(headers), "org-1", started.jobId),
    );
    const result = job.result as any;

    expect(result.counts).toMatchObject({ policies: 3, groups: 3 });
    // The restore writes the whole bundle in chunks, not one row at a time.
    expect(statements.filter((name) => name === "policy")).toHaveLength(1);
    expect(statements.filter((name) => name === "enterprise_group")).toHaveLength(1);
  });

  it("binds an uploaded restore approval to the exact bundle", async () => {
    const { service, db } = makeContext();
    db.store.approval_policy.push({
      id: "policy-restore",
      organizationId: "org-1",
      action: "policy.delete",
      scopeType: "tenant",
      scopeId: null,
      approverPermission: null,
      approverRole: "admin",
      approvalsRequired: 1,
      createdByAccountId: "user-1",
      createdAt: now,
      updatedAt: now,
    });
    const bundleA = {
      version: 1,
      exportedAt: now.toISOString(),
      tenant: { name: "Acme" },
      groups: [],
      policies: [],
      applications: [],
      preRegistrations: [],
    };
    const bundleB = { ...bundleA, tenant: { name: "Other tenant" } };
    const blocked = await runEffect(
      Effect.result(
        service.restoreTenantBackupFromUpload(request(headers), "org-1", {
          confirm: "acme",
          bundle: bundleA,
        }),
      ),
    );

    expect((blocked as any).failure._tag).toBe("ApprovalRequired");
    const approval = db.store.approval_request[0];

    expect(approval.payloadSummary["Bundle SHA-256"]).toMatch(/^[a-f0-9]{64}$/);
    expect(approval.payloadSummary.Tenant).toBe("Acme");
    approval.status = "approved";

    const mismatch = await runEffect(
      Effect.result(
        service.restoreTenantBackupFromUpload(
          request({ ...headers, "x-mattrax-approval": approval.id }),
          "org-1",
          { confirm: "acme", bundle: bundleB },
        ),
      ),
    );

    expect((mismatch as any).failure.message).toContain("different request");
    // The mismatched attempt must not consume the approval.
    expect(approval.consumedAt).toBeNull();

    const matched = await runEffect(
      service.restoreTenantBackupFromUpload(
        request({ ...headers, "x-mattrax-approval": approval.id }),
        "org-1",
        { confirm: "acme", bundle: bundleA },
      ),
    );
    const matchedJob = await runEffect(
      service.getTenantJob(request(headers), "org-1", matched.jobId),
    );

    expect((matchedJob.result as any).preRestoreBackupId).toBeTruthy();
  });

  it("rejects an oversized uploaded restore before creating an approval", async () => {
    const { service, db } = makeContext();
    db.store.approval_policy.push({
      id: "policy-restore",
      organizationId: "org-1",
      action: "policy.delete",
      scopeType: "tenant",
      scopeId: null,
      approverPermission: null,
      approverRole: "admin",
      approvalsRequired: 1,
      createdByAccountId: "user-1",
      createdAt: now,
      updatedAt: now,
    });

    await expect(
      runEffect(
        service.restoreTenantBackupFromUpload(request(headers), "org-1", {
          confirm: "acme",
          bundle: {
            version: 1,
            tenant: { name: "Acme", metadata: { blob: "x".repeat(9 * 1024 * 1024) } },
            groups: [],
            policies: [],
            applications: [],
            preRegistrations: [],
          },
        }),
      ),
    ).rejects.toBeInstanceOf(EnterpriseBadRequest);
    expect(db.store.approval_request).toHaveLength(0);
  });

  it("validates an uploaded bundle before creating an approval", async () => {
    const { service, db } = makeContext();
    db.store.approval_policy.push({
      id: "policy-restore",
      organizationId: "org-1",
      action: "policy.delete",
      scopeType: "tenant",
      scopeId: null,
      approverPermission: null,
      approverRole: "admin",
      approvalsRequired: 1,
      createdByAccountId: "user-1",
      createdAt: now,
      updatedAt: now,
    });

    await expect(
      runEffect(
        service.restoreTenantBackupFromUpload(request(headers), "org-1", {
          confirm: "acme",
          bundle: {
            version: 2,
            tenant: { name: "Acme" },
            groups: [],
            policies: [],
            applications: [],
            preRegistrations: [],
          },
        }),
      ),
    ).rejects.toBeInstanceOf(EnterpriseBadRequest);
    expect(db.store.approval_request).toHaveLength(0);
    expect(db.store.backup_run).toHaveLength(0);
  });

  it("previews changed policy configurations without writing", async () => {
    const { service, db } = makeContext();
    db.store.policy.push({
      id: "policy-1",
      organizationId: "org-1",
      name: "Baseline",
      notes: null,
      priority: 0,
      enabled: true,
      createdAt: now,
      updatedAt: now,
    });
    db.store.configuration.push({
      kind: "mttx.apple.device",
      policyId: "policy-1",
      scope: "device",
      data: { camera: false },
      hash: "old-hash",
    });

    const bundle = {
      version: 1,
      tenant: { name: "Acme" },
      groups: [],
      policies: [
        {
          key: "p1",
          name: "Baseline",
          configurations: { "mttx.apple.device": { camera: true } },
        },
      ],
      applications: [],
      preRegistrations: [],
    };
    const preview = await runEffect(
      service.previewTenantBackupRestore(request(headers), "org-1", { bundle }),
    );

    expect(preview.changedPolicies).toEqual(["Baseline"]);
    expect(db.store.configuration[0].data).toEqual({ camera: false });

    const unchanged = await runEffect(
      service.previewTenantBackupRestore(request(headers), "org-1", {
        bundle: {
          ...bundle,
          policies: [
            {
              key: "p1",
              name: "Baseline",
              configurations: { "mttx.apple.device": { camera: false } },
            },
          ],
        },
      }),
    );

    expect(unchanged.changedPolicies).toEqual([]);
  });

  it("requires the tenant slug to confirm an uploaded restore", async () => {
    const { service } = makeContext();
    const run = await runEffect(service.runTenantBackup(request(headers), "org-1"));
    const download = await runEffect(
      service.downloadTenantBackup(request(headers), "org-1", run.id),
    );
    const bundle = JSON.parse(download.content);

    await expect(
      runEffect(
        service.restoreTenantBackupFromUpload(request(headers), "org-1", {
          confirm: "wrong",
          bundle,
        }),
      ),
    ).rejects.toBeInstanceOf(EnterpriseBadRequest);
  });

  it("rejects an uploaded restore for a role without backups.write", async () => {
    const { service } = makeContext("admin");

    await expect(
      runEffect(
        service.restoreTenantBackupFromUpload(request(headers), "org-1", {
          confirm: "acme",
          bundle: {
            version: 1,
            tenant: { name: "Acme" },
            groups: [],
            policies: [],
            applications: [],
            preRegistrations: [],
          },
        }),
      ),
    ).rejects.toBeInstanceOf(EnterprisePermissionDenied);
  });

  it("rejects manual backup and listing for non-owners", async () => {
    const { service } = makeContext("admin");
    await expect(
      runEffect(service.runTenantBackup(request(headers), "org-1")),
    ).rejects.toBeInstanceOf(EnterprisePermissionDenied);
    await expect(
      runEffect(service.listTenantBackups(request(headers), "org-1")),
    ).rejects.toBeInstanceOf(EnterprisePermissionDenied);
  });

  it("does not expose another tenant's backup by id", async () => {
    const { service, db } = makeContext();
    db.store.backup_run.push({
      id: "foreign",
      organizationId: "org-2",
      status: "succeeded",
      r2Key: "backups/org-2/x.json",
      sizeBytes: 1,
      startedAt: now,
      completedAt: now,
      error: null,
      trigger: "manual",
      retention: "default",
    });
    await expect(
      runEffect(service.downloadTenantBackup(request(headers), "org-1", "foreign")),
    ).rejects.toBeInstanceOf(EnterpriseNotFound);
  });

  it("pins and deletes a run through the API", async () => {
    const { service, db } = makeContext();
    const run = await runEffect(service.runTenantBackup(request(headers), "org-1"));

    const pinned = await runEffect(service.pinTenantBackup(request(headers), "org-1", run.id));
    expect(pinned.retention).toBe("pinned");

    const unpinned = await runEffect(service.unpinTenantBackup(request(headers), "org-1", run.id));
    expect(unpinned.retention).toBe("default");

    await runEffect(service.deleteTenantBackup(request(headers), "org-1", run.id));
    expect(db.store.backup_run).toHaveLength(0);
  });

  it("reports what tenant deletion reclaimed", async () => {
    const { service, db } = makeContext();

    const result = await runEffect(service.deleteTenant(request(headers), "org-1"));

    expect(result).toMatchObject({
      status: "ok",
      reclaimed: { devices: 0, objects: 0, subscription: "none" },
    });
    expect(db.store.organization).toHaveLength(0);
    expect(db.store.tenant_deletion.at(0)).toMatchObject({
      organizationId: "org-1",
      status: "completed",
    });
  });
});
