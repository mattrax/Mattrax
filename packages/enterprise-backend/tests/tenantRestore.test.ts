import { Effect, Schema } from "effect";
import { describe, expect, it } from "vitest";
import type { R2Bucket } from "@mattrax/enterprise-core";
import type { BackupActionError } from "../src/Tenant/backup.ts";
import {
  isTenantApplicationObjectKey,
  parseTenantRestoreBundle,
  redactAuditObjectKeys,
  restoreTenantFromBackup,
  restoreTenantFromUploadedBundle,
} from "../src/Tenant/tenantRestore.ts";
import type { TenantRestoreError } from "../src/Tenant/restoreError.ts";
import { buildTenantExport } from "../src/Tenant/tenantExport.ts";
import { makeDb, makeOrganization, runEffect, runWithBucket } from "./helpers.js";

const failureReason = (failure: BackupActionError | TenantRestoreError | null) => failure?.reason;

const startedAt = new Date("2026-10-01T00:00:00Z");

const bundle = {
  version: 1,
  exportedAt: startedAt.toISOString(),
  tenant: {
    name: "Acme Restored",
    slug: "acme",
    displayName: "Acme",
    brandColor: "#112233",
  },
  members: [],
  groups: [
    {
      key: "group-1",
      name: "All devices",
      policyKeys: ["policy-1"],
      devices: [{ key: "device-1", name: "Laptop", serial: "SERIAL-1" }],
    },
  ],
  policies: [{ key: "policy-1", name: "Baseline", configurations: {} }],
  applications: [],
  preRegistrations: [],
  scepCertificates: [],
  auditLog: [],
};

const makeStorage = (entries: Record<string, string> = {}) => {
  const objects = new Map(Object.entries(entries));

  const storage: R2Bucket = {
    put: async (key, value) => {
      objects.set(key, String(value));

      return { key, version: "1", size: 1, etag: "e", httpEtag: "e", uploaded: startedAt };
    },
    head: async () => null,
    get: async (key) => {
      const body = objects.get(key);

      if (body === undefined) return null;

      return {
        key,
        version: "1",
        size: body.length,
        etag: "e",
        httpEtag: "e",
        uploaded: startedAt,
        body: new ReadableStream(),
        bodyUsed: false,
        text: async () => body,
        arrayBuffer: async () => new TextEncoder().encode(body).buffer,
        json: async () => JSON.parse(body),
        blob: async () => new Blob([body]),
      };
    },
    delete: async (keys) => {
      for (const key of Schema.is(Schema.String)(keys) ? [keys] : keys) objects.delete(key);
    },
    list: async () => ({ objects: [], truncated: false, delimitedPrefixes: [] }),
  };

  return { storage, objects };
};

const makeContext = () => {
  const db = makeDb();
  const timestamp = new Date();

  const organization = makeOrganization({
    id: "org-1",
    name: "Acme",
    slug: "acme",
    createdAt: timestamp,
    updatedAt: timestamp,
  });

  db.store.organization.push(organization);
  db.store.device.push({
    id: "device-1",
    organizationId: "org-1",
    proto: "apple",
    status: "enrolled",
    name: "Laptop",
    model: null,
    modelIdentifier: null,
    serial: "SERIAL-1",
    enrolledAt: timestamp,
    lastSeenAt: timestamp,
    notes: null,
    assetTag: null,
    physicalName: null,
    vendor: null,
    osEdition: null,
    osVersion: null,
    osBuild: null,
    diskTotal: null,
    diskUsed: null,
    fileVaultEnabled: null,
  });
  db.store.policy.push({
    id: "old-policy",
    organizationId: "org-1",
    name: "Old policy",
    notes: null,
    priority: 0,
    createdAt: timestamp,
    updatedAt: timestamp,
  });
  db.store.enterprise_group.push({
    id: "old-group",
    organizationId: "org-1",
    name: "Old group",
    notes: null,
    createdAt: timestamp,
    updatedAt: timestamp,
  });
  db.store.backup_run.push({
    id: "run-1",
    organizationId: "org-1",
    status: "succeeded",
    r2Key: "backups/org-1/run-1.json",
    sizeBytes: 100,
    startedAt,
    completedAt: startedAt,
    error: null,
    trigger: "manual",
    retention: "default",
  });

  const { storage, objects } = makeStorage({
    "backups/org-1/run-1.json": JSON.stringify(bundle),
  });

  return { db, storage, objects, organization };
};

describe("in-place tenant restore", () => {
  it("restores nested group edges and exclusions", async () => {
    const { db, storage, objects, organization } = makeContext();

    db.store.user.push({
      id: "user-1",
      organizationId: "org-1",
      name: "Ada",
      email: "ada@acme.test",
      externalId: null,
      source: "manual",
      disabled: false,
      createdAt: startedAt,
      updatedAt: startedAt,
    });

    const nested = {
      ...bundle,
      groups: [
        {
          key: "group-child",
          name: "Child",
          policyKeys: [],
          devices: [{ key: "device-1", name: "Laptop", serial: "SERIAL-1" }],
        },
        {
          key: "group-parent",
          name: "Parent",
          policyKeys: [],
          childGroupKeys: ["group-child"],
          excludedUserEmails: ["ada@acme.test"],
          excludedDeviceKeys: [],
        },
      ],
    };

    objects.set("backups/org-1/run-1.json", JSON.stringify(nested));

    await runWithBucket(
      restoreTenantFromBackup(db, organization, {
        backupId: "run-1",
        actor: { accountId: "user-1", email: "owner@example.com" },
        confirm: "acme",
        now: new Date("2026-11-01T00:00:00Z"),
      }),
      storage,
    );

    const parent = db.store.enterprise_group.find(
      (group: { name: string }) => group.name === "Parent",
    );

    const child = db.store.enterprise_group.find(
      (group: { name: string }) => group.name === "Child",
    );

    expect(db.store.group_group).toMatchObject([
      { parentGroupId: parent.id, childGroupId: child.id },
    ]);

    // Inherited rows are re-derived from the edge, not trusted from the bundle.
    expect(db.store.group_device).toContainEqual({
      groupId: parent.id,
      deviceId: "device-1",
      source: "nested",
    });

    expect(db.store.group_exclusion).toMatchObject([
      { groupId: parent.id, target: "user", targetId: "user-1" },
    ]);
  });

  it("preserves software catalogue provenance on restore", async () => {
    const { db, storage, objects, organization } = makeContext();

    objects.set(
      "backups/org-1/run-1.json",
      JSON.stringify({
        ...bundle,
        applications: [
          {
            key: "app-1",
            name: "Slack",
            platform: "apple",
            source: "store",
            storeId: "803453959",
            groupKeys: [],
            catalogueTitleId: "slack",
            catalogueMethodId: "macos-app-store",
            catalogueTarget: "macos",
            catalogueKind: "apple-app-store",
          },
        ],
      }),
    );

    await runWithBucket(
      restoreTenantFromBackup(db, organization, {
        backupId: "run-1",
        actor: { accountId: "user-1", email: "owner@example.com" },
        confirm: "acme",
        now: new Date("2026-11-01T00:00:00Z"),
      }),
      storage,
    );

    expect(db.store.application[0]).toMatchObject({
      name: "Slack",
      catalogueTitleId: "slack",
      catalogueMethodId: "macos-app-store",
      catalogueTarget: "macos",
      catalogueKind: "apple-app-store",
    });
  });

  it("remaps group references in dynamic rules to the restored ids", async () => {
    const { db, storage, objects, organization } = makeContext();

    const linked = {
      ...bundle,
      groups: [
        { key: "group-pilot", name: "Pilot", policyKeys: [], devices: [] },
        {
          key: "group-ring",
          name: "Ring",
          kind: "dynamic",
          rules: {
            version: 1,
            all: [{ field: "group", op: "in", value: ["group-pilot"] }],
          },
          policyKeys: [],
          devices: [],
        },
      ],
    };

    objects.set("backups/org-1/run-1.json", JSON.stringify(linked));

    await runWithBucket(
      restoreTenantFromBackup(db, organization, {
        backupId: "run-1",
        actor: { accountId: "user-1", email: "owner@example.com" },
        confirm: "acme",
        now: new Date("2026-11-01T00:00:00Z"),
      }),
      storage,
    );

    const pilot = db.store.enterprise_group.find(
      (group: { name: string }) => group.name === "Pilot",
    );
    const ring = db.store.enterprise_group.find((group: { name: string }) => group.name === "Ring");

    expect(ring.rules).toEqual({
      version: 1,
      all: [{ field: "group", op: "in", value: [pilot.id] }],
    });
    // The old exported key must not survive as a dangling criterion.
    expect(JSON.stringify(ring.rules)).not.toContain("group-pilot");
  });

  it("rejects a restored dynamic rule that names a group outside the backup", async () => {
    const { db, storage, objects, organization } = makeContext();

    const dangling = {
      ...bundle,
      groups: [
        {
          key: "group-ring",
          name: "Ring",
          kind: "dynamic",
          rules: { version: 1, all: [{ field: "group", op: "in", value: ["gone"] }] },
          policyKeys: [],
          devices: [],
        },
      ],
    };

    objects.set("backups/org-1/run-1.json", JSON.stringify(dangling));

    const failure = await runWithBucket(
      restoreTenantFromBackup(db, organization, {
        backupId: "run-1",
        actor: { accountId: "user-1", email: "owner@example.com" },
        confirm: "acme",
        now: new Date("2026-11-01T00:00:00Z"),
      }).pipe(Effect.flip),
      storage,
    );

    expect(failure).toMatchObject({ reason: "invalid_bundle" });
    expect(failure.message).toMatch(/not in this backup/i);
  });

  it("replaces configuration, keeps devices, and takes a pinned pre-restore snapshot", async () => {
    const { db, storage, objects, organization } = makeContext();

    const result = await runWithBucket(
      restoreTenantFromBackup(db, organization, {
        backupId: "run-1",
        actor: { accountId: "user-1", email: "owner@example.com" },
        confirm: "acme",
        now: new Date("2026-11-01T00:00:00Z"),
      }),
      storage,
    );

    expect(result).toMatchObject({
      backupId: "run-1",
      counts: { groups: 1, policies: 1, devices: 1 },
      skipped: { devices: 0 },
    });

    // The snapshot is pinned so retention cannot remove the rollback point.
    const snapshot = db.store.backup_run.find(
      (run: { id: string }) => run.id === result.preRestoreBackupId,
    );

    expect(snapshot).toMatchObject({
      status: "succeeded",
      retention: "pinned",
    });
    expect([...objects.keys()].some((key) => key.startsWith("backups/org-1/"))).toBe(true);

    expect(db.store.policy.map((row: { name: string }) => row.name)).toEqual(["Baseline"]);
    expect(db.store.enterprise_group.map((row: { name: string }) => row.name)).toEqual([
      "All devices",
    ]);
    expect(db.store.group_policy).toHaveLength(1);
    expect(db.store.group_device).toMatchObject([{ deviceId: "device-1" }]);
    expect(db.store.enterprise_group[0].directoryGroupId ?? null).toBeNull();
    expect(db.store.organization[0]).toMatchObject({
      name: "Acme Restored",
      displayName: "Acme",
      brandColor: "#112233",
      // Restoring never renames the tenant URL.
      slug: "acme",
    });
    expect(db.store.audit_log.at(-1)).toMatchObject({
      action: "tenant.restored",
      targetType: "tenant",
    });
    expect(db.store.device).toHaveLength(1);
  });

  it("restores an uploaded bundle without a stored backup id", async () => {
    const { db, storage, organization } = makeContext();

    const result = await runWithBucket(
      restoreTenantFromUploadedBundle(db, organization, {
        bundle,
        actor: { accountId: "user-1", email: "owner@example.com" },
        confirm: "acme",
        now: new Date("2026-11-01T00:00:00Z"),
      }),
      storage,
    );

    expect(result).not.toHaveProperty("backupId");
    expect(result).toMatchObject({
      counts: { groups: 1, policies: 1, devices: 1 },
      skipped: { devices: 0 },
    });
    expect(db.store.policy.map((row: { name: string }) => row.name)).toEqual(["Baseline"]);
    expect(db.store.enterprise_group.map((row: { name: string }) => row.name)).toEqual([
      "All devices",
    ]);

    const audit = db.store.audit_log.find(
      (row: { action: string }) => row.action === "tenant.restored",
    );

    expect(audit?.metadata).toMatchObject({
      source: "upload",
      exportedAt: startedAt.toISOString(),
    });
    expect(audit?.metadata.backupId).toBeUndefined();
  });

  it("rejects an uploaded bundle without the slug confirmation", async () => {
    const { db, storage, organization } = makeContext();

    const failure = await runWithBucket(
      Effect.match(
        restoreTenantFromUploadedBundle(db, organization, {
          bundle,
          actor: { accountId: "user-1", email: "owner@example.com" },
          confirm: "wrong",
        }),
        { onFailure: (error) => error, onSuccess: () => null },
      ),
      storage,
    );

    expect(failureReason(failure)).toBe("invalid_bundle");
    expect(db.store.backup_run).toHaveLength(1);
    expect(db.store.policy.map((row: { name: string }) => row.name)).toEqual(["Old policy"]);
  });

  it("rejects an uploaded bundle from an incompatible version before writing", async () => {
    const { db, storage, organization } = makeContext();

    const failure = await runWithBucket(
      Effect.match(
        restoreTenantFromUploadedBundle(db, organization, {
          bundle: { ...bundle, version: 2 },
          actor: { accountId: "user-1", email: "owner@example.com" },
          confirm: "acme",
        }),
        { onFailure: (error) => error, onSuccess: () => null },
      ),
      storage,
    );

    expect(failureReason(failure)).toBe("invalid_bundle");
    expect(db.store.backup_run).toHaveLength(1);
    expect(db.store.policy.map((row: { name: string }) => row.name)).toEqual(["Old policy"]);
  });

  it("round-trips direct device policy and application assignments", async () => {
    const { db, storage, objects, organization } = makeContext();

    db.store.application.push({
      id: "app-1",
      organizationId: "org-1",
      name: "Slack",
      platform: "apple",
      bundleId: null,
      version: null,
      source: "store",
      manifestUrl: null,
      storeId: "803453959",
      fileName: null,
      contentType: null,
      size: null,
      sha256: null,
      r2Key: null,
      notes: null,
      createdAt: startedAt,
      updatedAt: startedAt,
    });

    // A direct exclusion and a direct app assignment. Neither is derived from
    // group membership, which is exactly what the restore used to drop.
    db.store.device_policy.push({ deviceId: "device-1", policyId: "old-policy", mode: "exclude" });
    db.store.application_device.push({ deviceId: "device-1", applicationId: "app-1" });

    const exported = await runEffect(
      buildTenantExport(db, organization, { now: new Date("2026-10-02T00:00:00Z") }),
    );

    expect(exported.bundle.deviceAssignments).toMatchObject([
      {
        deviceKey: "device-1",
        deviceSerial: "SERIAL-1",
        policyKeys: [],
        excludedPolicyKeys: ["old-policy"],
        applicationKeys: ["app-1"],
      },
    ]);

    objects.set("backups/org-1/run-2.json", exported.body);
    db.store.backup_run.push({
      id: "run-2",
      organizationId: "org-1",
      status: "succeeded",
      r2Key: "backups/org-1/run-2.json",
      sizeBytes: exported.body.length,
      startedAt,
      completedAt: startedAt,
      error: null,
      trigger: "manual",
      retention: "default",
    });

    const result = await runWithBucket(
      restoreTenantFromBackup(db, organization, {
        backupId: "run-2",
        actor: { accountId: "user-1", email: "owner@example.com" },
        confirm: "acme",
        now: new Date("2026-11-02T00:00:00Z"),
      }),
      storage,
    );

    expect(result.counts.deviceAssignments).toBe(2);
    expect(result.skipped.deviceAssignments).toBe(0);

    const policy = db.store.policy.find(
      (row: { organizationId: string }) => row.organizationId === "org-1",
    )!;

    const application = db.store.application.find(
      (row: { organizationId: string }) => row.organizationId === "org-1",
    )!;

    expect(db.store.device_policy).toEqual([
      { deviceId: "device-1", policyId: policy.id, mode: "exclude" },
    ]);
    expect(db.store.application_device).toEqual([
      { deviceId: "device-1", applicationId: application.id },
    ]);
    expect(db.store.audit_log.at(-1)).toMatchObject({
      action: "tenant.restored",
      metadata: { counts: { deviceAssignments: 2 } },
    });
  });

  it("skips a device assignment whose device no longer exists", async () => {
    const { db, storage, objects, organization } = makeContext();

    objects.set(
      "backups/org-1/run-1.json",
      JSON.stringify({
        ...bundle,
        deviceAssignments: [
          {
            deviceKey: "deleted-device",
            deviceSerial: "GONE-1",
            policyKeys: ["policy-1"],
            excludedPolicyKeys: [],
            applicationKeys: [],
          },
        ],
      }),
    );

    const result = await runWithBucket(
      restoreTenantFromBackup(db, organization, {
        backupId: "run-1",
        actor: { accountId: "user-1", email: "owner@example.com" },
        confirm: "acme",
        now: new Date("2026-11-01T00:00:00Z"),
      }),
      storage,
    );

    expect(result.counts.deviceAssignments).toBe(0);
    expect(result.skipped).toMatchObject({ deviceAssignments: 1 });
    expect(db.store.device_policy).toEqual([]);
    // The rest of the restore still applies.
    expect(db.store.policy.map((row: { name: string }) => row.name)).toEqual(["Baseline"]);
  });

  it("restores directory users and their policy assignments", async () => {
    const { db, storage, objects, organization } = makeContext();

    const withDirectoryUsers = {
      ...bundle,
      directoryUsers: [
        {
          email: "person@example.com",
          name: "Directory Person",
          externalId: "scim-person",
          source: "scim",
          disabled: false,
        },
      ],
      userAssignments: [
        {
          email: "person@example.com",
          policyKeys: ["policy-1"],
          excludedPolicyKeys: [],
        },
      ],
    };

    db.store.backup_run.push({
      id: "run-2",
      organizationId: "org-1",
      status: "succeeded",
      r2Key: "backups/org-1/run-2.json",
      sizeBytes: 100,
      startedAt,
      completedAt: startedAt,
      error: null,
      trigger: "manual",
      retention: "default",
    });
    objects.set("backups/org-1/run-2.json", JSON.stringify(withDirectoryUsers));

    await runWithBucket(
      restoreTenantFromBackup(db, organization, {
        backupId: "run-2",
        actor: { accountId: "user-1", email: "owner@example.com" },
        confirm: "acme",
        now: new Date("2026-11-01T00:00:00Z"),
      }),
      storage,
    );

    const restoredUser = db.store.user.find(
      (user: { email: string }) => user.email === "person@example.com",
    );

    expect(restoredUser).toMatchObject({
      organizationId: "org-1",
      name: "Directory Person",
      externalId: "scim-person",
      source: "scim",
      disabled: false,
    });
    expect(db.store.user_policy).toMatchObject([
      { userId: restoredUser!.id, policyId: db.store.policy[0]!.id, mode: "include" },
    ]);
  });

  it("round-trips a directory link and directory-group application assignments", async () => {
    const { db, storage, objects, organization } = makeContext();

    const timestamp = new Date("2026-11-01T00:00:00Z");

    db.store.user_group.push({
      id: "directory-1",
      organizationId: "org-1",
      name: "Engineering",
      externalId: "entra-group-1",
      description: null,
      source: "graph",
      createdAt: timestamp,
      updatedAt: timestamp,
    });
    db.store.user.push({
      id: "directory-user-1",
      organizationId: "org-1",
      name: "Ada",
      email: "ada@acme.test",
      externalId: "entra-user-1",
      source: "entra",
      disabled: false,
      createdAt: timestamp,
      updatedAt: timestamp,
    });
    db.store.user_group_member.push({ groupId: "directory-1", userId: "directory-user-1" });
    db.store.device_user.push({
      organizationId: "org-1",
      deviceId: "device-1",
      userId: "directory-user-1",
      source: "manual",
      createdAt: timestamp,
    });
    db.store.enterprise_group.push({
      id: "group-linked",
      organizationId: "org-1",
      name: "Engineering devices",
      notes: null,
      kind: "manual",
      rules: null,
      directoryGroupId: "directory-1",
      lastEvaluatedAt: timestamp,
      createdAt: timestamp,
      updatedAt: timestamp,
    });
    db.store.group_device.push({
      groupId: "group-linked",
      deviceId: "device-1",
      source: "directory",
    });
    db.store.application.push({
      id: "app-1",
      organizationId: "org-1",
      name: "Slack",
      platform: "apple",
      bundleId: null,
      version: null,
      source: "store",
      manifestUrl: null,
      storeId: "803453959",
      fileName: null,
      contentType: null,
      size: null,
      sha256: null,
      r2Key: null,
      notes: "Internal licensing note",
      selfServiceDescription: "Request Slack for your Mac.",
      createdAt: timestamp,
      updatedAt: timestamp,
    });
    db.store.user_group_application.push({
      organizationId: "org-1",
      groupId: "directory-1",
      applicationId: "app-1",
      createdAt: timestamp,
    });

    const exported = await runEffect(
      buildTenantExport(db, organization, { now: new Date("2026-10-02T00:00:00Z") }),
    );

    expect(exported.bundle.groups).toEqual(
      expect.arrayContaining([
        expect.objectContaining({ key: "group-linked", directoryGroupId: "directory-1" }),
      ]),
    );
    expect(exported.bundle.applications).toEqual(
      expect.arrayContaining([
        expect.objectContaining({
          key: "app-1",
          userGroupIds: ["directory-1"],
          selfServiceDescription: "Request Slack for your Mac.",
        }),
      ]),
    );

    objects.set("backups/org-1/run-2.json", exported.body);
    db.store.backup_run.push({
      id: "run-2",
      organizationId: "org-1",
      status: "succeeded",
      r2Key: "backups/org-1/run-2.json",
      sizeBytes: exported.body.length,
      startedAt,
      completedAt: startedAt,
      error: null,
      trigger: "manual",
      retention: "default",
    });

    const restored = await runWithBucket(
      restoreTenantFromBackup(db, organization, {
        backupId: "run-2",
        actor: { accountId: "user-1", email: "owner@example.com" },
        confirm: "acme",
        now: new Date("2026-11-02T00:00:00Z"),
      }),
      storage,
    );

    expect(restored.skipped.directoryLinks).toBe(0);

    const restoredGroup = db.store.enterprise_group.find(
      (row: { name: string }) => row.name === "Engineering devices",
    )!;

    expect(restoredGroup).toMatchObject({ name: "Engineering devices" });
    expect(restoredGroup.directoryGroupId).toBe("directory-1");
    expect(db.store.group_device).toMatchObject([
      { groupId: restoredGroup.id, deviceId: "device-1", source: "directory" },
    ]);

    const restoredApplication = db.store.application.find(
      (row: { organizationId: string }) => row.organizationId === "org-1",
    )!;

    expect(restoredApplication).toMatchObject({
      selfServiceDescription: "Request Slack for your Mac.",
      notes: "Internal licensing note",
    });
    expect(db.store.user_group_application).toMatchObject([
      {
        organizationId: "org-1",
        groupId: "directory-1",
        applicationId: restoredApplication.id,
      },
    ]);
  });

  it("refuses a restore the operator did not confirm", async () => {
    const { db, storage, organization } = makeContext();

    const failure = await runWithBucket(
      Effect.match(
        restoreTenantFromBackup(db, organization, {
          backupId: "run-1",
          actor: { accountId: "user-1", email: "owner@example.com" },
          confirm: "wrong",
        }),
        { onFailure: (error) => error, onSuccess: () => null },
      ),
      storage,
    );

    expect(failureReason(failure)).toBe("invalid_bundle");
    expect(db.store.backup_run).toHaveLength(1);
  });

  it("leaves the tenant untouched when the bundle is invalid", async () => {
    const { db, storage, organization } = makeContext();

    const invalidStorage: R2Bucket = {
      ...storage,
      get: async (key) => {
        const body = "{}";

        return {
          key,
          version: "1",
          size: body.length,
          etag: "e",
          httpEtag: "e",
          uploaded: startedAt,
          body: new ReadableStream(),
          bodyUsed: false,
          text: async () => body,
          arrayBuffer: async () => new TextEncoder().encode(body).buffer,
          json: async () => JSON.parse(body),
          blob: async () => new Blob([body]),
        };
      },
    };

    const failure = await runWithBucket(
      Effect.match(
        restoreTenantFromBackup(db, organization, {
          backupId: "run-1",
          actor: { accountId: "user-1", email: "owner@example.com" },
          confirm: "acme",
        }),
        { onFailure: (error) => error, onSuccess: () => null },
      ),
      invalidStorage,
    );

    expect(failureReason(failure)).toBe("invalid_bundle");
    // Validation happens before the snapshot and before any write.
    expect(db.store.backup_run).toHaveLength(1);
    expect(db.store.policy.map((row: { name: string }) => row.name)).toEqual(["Old policy"]);
  });

  it("does not downgrade an existing tenant when restoring a legacy bundle", async () => {
    const { db, storage, organization } = makeContext();

    db.store.enterprise_enrollment.push({
      id: "enr-1",
      organizationId: "org-1",
      code: null,
      enrollmentAccess: "account",
      directoryEnrollmentEnabled: false,
      enabledApple: true,
      enabledWindows: true,
      enabledAndroid: false,
      enabledAssetTag: false,
      maxDevices: 100,
      createdAt: startedAt,
      updatedAt: startedAt,
    });

    await runWithBucket(
      restoreTenantFromUploadedBundle(db, organization, {
        bundle: {
          ...bundle,
          // No enrollmentAccess/directoryEnrollmentEnabled: this is a bundle
          // captured before the policy existed.
          enrollment: {
            code: "legacy",
            enabledApple: true,
            enabledWindows: true,
            enabledAndroid: false,
            enabledAssetTag: false,
            maxDevices: 25,
          },
        },
        actor: { accountId: "user-1", email: "owner@example.com" },
        confirm: "acme",
        now: new Date("2026-11-01T00:00:00Z"),
      }),
      storage,
    );

    expect(db.store.enterprise_enrollment[0]).toMatchObject({
      code: "legacy",
      maxDevices: 25,
      enrollmentAccess: "account",
      directoryEnrollmentEnabled: false,
    });

    // A tenant without an enrollment row was captured under the legacy link,
    // so the insert branch keeps the bundle's open behaviour.
    const fresh = makeOrganization({
      id: "org-2",
      name: "Fresh",
      slug: "fresh",
      createdAt: startedAt,
      updatedAt: startedAt,
    });
    db.store.organization.push(fresh);

    await runWithBucket(
      restoreTenantFromUploadedBundle(db, fresh, {
        bundle: {
          ...bundle,
          enrollment: {
            code: "legacy",
            enabledApple: true,
            enabledWindows: true,
            enabledAndroid: false,
            enabledAssetTag: false,
            maxDevices: 25,
          },
        },
        actor: { accountId: "user-1", email: "owner@example.com" },
        confirm: "fresh",
        now: new Date("2026-11-01T00:00:00Z"),
      }),
      storage,
    );

    expect(
      db.store.enterprise_enrollment.find((row: any) => row.organizationId === "org-2"),
    ).toMatchObject({
      enrollmentAccess: "open",
      directoryEnrollmentEnabled: true,
    });
  });
});

describe("application object ownership", () => {
  const uploadedApplication = (r2Key: string) => ({
    key: "app-1",
    name: "Fixture",
    platform: "apple",
    source: "upload",
    bundleId: null,
    version: null,
    manifestUrl: null,
    storeId: null,
    fileName: "Fixture.pkg",
    contentType: "application/octet-stream",
    size: 12,
    sha256: "a".repeat(64),
    r2Key,
    notes: null,
    groupKeys: [],
    userGroupIds: [],
    installers: [
      {
        platform: "apple",
        source: "upload",
        bundleId: null,
        version: null,
        manifestUrl: null,
        storeId: null,
        fileName: "Fixture.pkg",
        contentType: "application/octet-stream",
        size: 12,
        sha256: "a".repeat(64),
        r2Key,
        minOsVersion: null,
        requiredCapability: null,
        priority: 0,
      },
    ],
  });

  it("never persists a foreign application or installer key and reports the file", async () => {
    const { db, storage, objects, organization } = makeContext();

    objects.set(
      "backups/org-1/run-1.json",
      JSON.stringify({
        ...bundle,
        applications: [uploadedApplication("a/org-2/app-1/sha")],
      }),
    );

    const result = await runWithBucket(
      restoreTenantFromBackup(db, organization, {
        backupId: "run-1",
        actor: { accountId: "user-1", email: "owner@example.com" },
        confirm: "acme",
        now: new Date("2026-11-01T00:00:00Z"),
      }),
      storage,
    );

    expect(db.store.application[0]).toMatchObject({ name: "Fixture", r2Key: null });
    expect(db.store.application_installer[0]).toMatchObject({
      fileName: "Fixture.pkg",
      r2Key: null,
    });
    expect(result.applicationsWithoutFiles).toBe(1);
    // The row (and therefore assignments) survives; only the object reference
    // is dropped.
    expect(db.store.application).toHaveLength(1);
  });

  it("keeps an object under the same tenant prefix", async () => {
    const { db, storage, objects, organization } = makeContext();
    const key = "a/org-1/app-1/sha";

    objects.set(
      "backups/org-1/run-1.json",
      JSON.stringify({ ...bundle, applications: [uploadedApplication(key)] }),
    );

    const result = await runWithBucket(
      restoreTenantFromBackup(db, organization, {
        backupId: "run-1",
        actor: { accountId: "user-1", email: "owner@example.com" },
        confirm: "acme",
        now: new Date("2026-11-01T00:00:00Z"),
      }),
      storage,
    );

    expect(db.store.application[0]).toMatchObject({ r2Key: key });
    expect(db.store.application_installer[0]).toMatchObject({ r2Key: key });
    expect(result.applicationsWithoutFiles).toBe(0);
  });

  it("does not accept a key from a tenant id that shares a prefix", () => {
    expect(isTenantApplicationObjectKey("org-1", "a/org-1/app/sha")).toBe(true);
    expect(isTenantApplicationObjectKey("org-1", "a/org-10/app/sha")).toBe(false);
    expect(isTenantApplicationObjectKey("org-1", "backups/org-2/run.json")).toBe(false);
    expect(isTenantApplicationObjectKey("org-1", null)).toBe(false);
  });

  it("redacts object-key shapes from audit metadata", () => {
    expect(
      redactAuditObjectKeys({
        key: "backups/org-2/run.json",
        r2Key: "a/org-2/app/sha",
        nested: { objectKey: "p/org-2/policy/sha", note: "kept" },
        safe: "backup completed",
      }),
    ).toEqual({
      key: "[redacted]",
      r2Key: "[redacted]",
      nested: { objectKey: "[redacted]", note: "kept" },
      safe: "backup completed",
    });
  });
});

describe("restore bundle validation", () => {
  it("rejects a dynamic group that is also directory-linked", async () => {
    const failure = await runEffect(
      Effect.match(
        parseTenantRestoreBundle(
          JSON.stringify({
            ...bundle,
            groups: [
              {
                key: "g",
                name: "G",
                kind: "dynamic",
                rules: { version: 1 },
                directoryGroupId: "directory-1",
                policyKeys: [],
                devices: [],
              },
            ],
          }),
        ),
        { onFailure: (error) => error, onSuccess: () => null },
      ),
    );

    expect(failureReason(failure)).toBe("invalid_bundle");
    expect(failure?.message).toContain("cannot also be linked");
  });

  it("rejects a group that references a missing policy", async () => {
    const failure = await runEffect(
      Effect.match(
        parseTenantRestoreBundle(
          JSON.stringify({
            ...bundle,
            groups: [{ key: "g", name: "G", policyKeys: ["missing"], devices: [] }],
          }),
        ),
        { onFailure: (error) => error, onSuccess: () => null },
      ),
    );

    expect(failureReason(failure)).toBe("invalid_bundle");
    expect(failure?.message).toContain("missing");
  });

  it("rejects an unsupported bundle version", async () => {
    const failure = await runEffect(
      Effect.match(parseTenantRestoreBundle(JSON.stringify({ ...bundle, version: 99 })), {
        onFailure: (error) => error,
        onSuccess: () => null,
      }),
    );

    expect(failure?.message).toContain("Unsupported backup version");
  });
});
