import { describe, expect, it } from "vitest";
import { ApplicationId, DeviceId, GroupId } from "@mattrax/crypto";
import { updatedAtPrecondition } from "@mattrax/enterprise-domain";
import {
  createPatchPolicy,
  deletePatchPolicy,
  devicePatchStatus,
  getPatchPolicyDetail,
  listPatchPolicies,
  queuePatchPolicyUpdates,
  updatePatchPolicy,
} from "../src/Policy/patchPolicy.ts";
import { makeDb, runEffect, schema } from "./helpers.js";
import type { Row } from "./helpers.js";

const now = new Date("2026-12-01T12:00:00.000Z");
const org = "org-1";

const application = (overrides: Partial<typeof schema.application.$inferInsert> = {}): Row => ({
  id: "app-1",
  organizationId: org,
  name: "Google Chrome",
  platform: "apple",
  bundleId: "com.google.Chrome",
  version: "120.0",
  source: "manifest",
  manifestUrl: "https://vendor.example/chrome.plist",
  storeId: null,
  fileName: null,
  contentType: null,
  size: null,
  sha256: null,
  r2Key: null,
  notes: null,
  catalogueTitleId: null,
  catalogueMethodId: null,
  catalogueTarget: null,
  catalogueKind: null,
  availability: "available",
  availabilityReason: null,
  lastSeenAt: now,
  removeOnUnassign: false,
  createdAt: now,
  updatedAt: now,
  ...overrides,
});

const installer = (
  overrides: Partial<typeof schema.applicationInstaller.$inferInsert> = {},
): Row => ({
  id: "installer-1",
  organizationId: org,
  applicationId: "app-1",
  platform: "apple",
  source: "manifest",
  bundleId: "com.google.Chrome",
  version: "121.0",
  manifestUrl: "https://vendor.example/chrome-121.plist",
  storeId: null,
  fileName: null,
  contentType: null,
  size: null,
  sha256: null,
  r2Key: null,
  minOsVersion: null,
  requiredCapability: null,
  priority: 1,
  provisioningExpiresAt: null,
  createdAt: now,
  updatedAt: now,
  ...overrides,
});

type DeviceOverrides = Partial<Record<keyof typeof schema.device.$inferInsert, Row[string]>>;

const device = (id: string, overrides: DeviceOverrides = {}): Row => ({
  id,
  organizationId: org,
  proto: "apple",
  status: "enrolled",
  name: id === "device-1" ? "Mac One" : "Mac Two",
  osEdition: "macOS",
  lastSeenAt: now,
  enrolledAt: now,
  inventoryUpdatedAt: now,
  ...overrides,
});

const inventory = (
  deviceId: string,
  version: string,
  overrides: Partial<typeof schema.deviceApplication.$inferInsert> = {},
): Row => ({
  deviceId,
  organizationId: org,
  bundleId: "com.google.Chrome",
  name: "Google Chrome",
  version,
  shortVersion: null,
  publisher: null,
  bundleSize: null,
  dynamicSize: null,
  hasUpdateAvailable: false,
  isManaged: true,
  lastReportedAt: now,
  ...overrides,
});

const policy = (overrides: Partial<typeof schema.patchPolicy.$inferInsert> = {}): Row => ({
  id: "policy-1",
  organizationId: org,
  applicationId: "app-1",
  name: "Chrome 121",
  platform: "apple",
  minimumVersion: "120.0",
  targetVersion: "121.0",
  allowDowngrade: false,
  patchUnknown: false,
  delivery: "automatic",
  action: "enforce",
  deferralDays: 0,
  deadlineDays: 7,
  retryLimit: 2,
  enabled: true,
  priority: 0,
  createdByAccountId: null,
  createdAt: now,
  updatedAt: now,
  ...overrides,
});

const assignment = (
  overrides: Partial<typeof schema.patchPolicyAssignment.$inferInsert> = {},
): Row => ({
  patchPolicyId: "policy-1",
  organizationId: org,
  targetType: "device",
  targetId: "device-1",
  mode: "include",
  createdAt: now,
  ...overrides,
});

const setup = (overrides: Parameters<typeof makeDb>[0] = {}) =>
  makeDb({
    application: [application()],
    application_installer: [installer()],
    device: [device("device-1"), device("device-2")],
    device_application: [inventory("device-1", "119.0"), inventory("device-2", "121.0")],
    patch_policy: [policy()],
    patch_policy_assignment: [assignment()],
    ...overrides,
  });

describe("patch compliance", () => {
  it("counts outdated and current devices from inventory", async () => {
    const db = setup();

    const detail = await runEffect(getPatchPolicyDetail(db, org, "policy-1"));

    expect(detail?.policy.counts).toMatchObject({
      total: 1,
      belowMinimum: 1,
      compliant: 0,
      nonCompliant: 1,
    });
    expect(detail?.devices[0]).toMatchObject({
      deviceId: "device-1",
      state: "below-minimum",
      reportedVersion: "119.0",
    });
    expect(detail?.capability.updateQueue).toBe("automatic");
    expect(detail?.policy.targetReachable).toBe(true);
  });

  it("honours include and exclude scope", async () => {
    const db = setup({
      patch_policy_assignment: [
        assignment({ targetType: "group", targetId: "group-1", mode: "include" }),
        assignment({ targetType: "device", targetId: "device-1", mode: "exclude" }),
      ],
      group_device: [
        { groupId: "group-1", deviceId: "device-1", source: "manual" },
        { groupId: "group-1", deviceId: "device-2", source: "manual" },
      ],
    });

    const detail = await runEffect(getPatchPolicyDetail(db, org, "policy-1"));

    expect(detail?.devices.map((row) => row.deviceId)).toEqual(["device-2"]);
    expect(detail?.policy.counts.current).toBe(1);
  });

  it("reports a target the catalogue cannot deliver", async () => {
    const db = setup({
      patch_policy: [policy({ targetVersion: "130.0" })],
    });

    const list = await runEffect(listPatchPolicies(db, org));

    expect(list.policies[0]).toMatchObject({
      targetReachable: false,
      effectiveTargetVersion: "130.0",
    });
    expect(list.policies[0]?.targetReachableDetail).toContain("newest catalogue installer");
  });

  it("uses the newest installer when no target is pinned", async () => {
    const db = setup({ patch_policy: [policy({ targetVersion: null })] });

    const detail = await runEffect(getPatchPolicyDetail(db, org, "policy-1"));

    expect(detail?.policy.effectiveTargetVersion).toBe("121.0");
  });
});

describe("patch policy persistence", () => {
  it("creates a policy and its scope", async () => {
    const db = makeDb({
      application: [application()],
      application_installer: [installer()],
      device: [device("device-1")],
    });

    const result = await runEffect(
      createPatchPolicy(
        db,
        org,
        "account-1",
        {
          name: "Update Chrome",
          applicationId: ApplicationId.fromParam("app-1"),
          targetVersion: "121.0",
          assignments: [
            {
              targetType: "device" as const,
              targetId: DeviceId.fromParam("device-1"),
              mode: "include" as const,
            },
          ],
        },
        now,
      ),
    );

    expect(result).toHaveProperty("id");
    expect(db.store.patch_policy).toHaveLength(1);
    expect(db.store.patch_policy[0]).toMatchObject({ platform: "apple", action: "enforce" });
    expect(db.store.patch_policy_assignment).toHaveLength(1);
  });

  it("accepts an empty target when an installer carries a version", async () => {
    const db = makeDb({
      application: [application()],
      application_installer: [installer()],
    });

    const result = await runEffect(
      createPatchPolicy(
        db,
        org,
        "account-1",
        {
          name: "Follow the newest installer",
          applicationId: ApplicationId.fromParam("app-1"),
        },
        now,
      ),
    );

    expect(result).toHaveProperty("id");
    expect(db.store.patch_policy[0]).toMatchObject({ targetVersion: null });
  });

  it("rejects an assignment target outside the tenant", async () => {
    const db = makeDb({ application: [application()] });

    const result = await runEffect(
      createPatchPolicy(
        db,
        org,
        "account-1",
        {
          name: "Update Chrome",
          applicationId: ApplicationId.fromParam("app-1"),
          targetVersion: "121.0",
          assignments: [
            {
              targetType: "group" as const,
              targetId: GroupId.fromParam("missing-group"),
            },
          ],
        },
        now,
      ),
    );

    expect(result).toHaveProperty("problem");
    expect(db.store.patch_policy).toHaveLength(0);
  });

  it("applies optimistic concurrency and deletes", async () => {
    const db = setup();

    const stale = await runEffect(
      updatePatchPolicy(
        db,
        org,
        "policy-1",
        { name: "Renamed" },
        now,
        updatedAtPrecondition({ expectedUpdatedAt: "2020-01-01T00:00:00.000Z" }),
      ),
    );
    expect(stale).toHaveProperty("stale");

    const updated = await runEffect(
      updatePatchPolicy(db, org, "policy-1", { name: "Renamed" }, now),
    );
    expect(updated).toMatchObject({ status: "ok" });
    expect(db.store.patch_policy[0]).toMatchObject({ name: "Renamed" });

    const removed = await runEffect(deletePatchPolicy(db, org, "policy-1"));
    expect(removed.deleted).toBe(true);
    expect(db.store.patch_policy).toHaveLength(0);
  });
});

describe("patch update queue", () => {
  it("queues an outdated device and is idempotent", async () => {
    const db = setup();

    const first = await runEffect(queuePatchPolicyUpdates(db, org, "policy-1", {}, now));

    expect(first).toMatchObject({ status: "ok", queuedDeviceIds: ["device-1"] });
    expect(db.store.patch_update).toHaveLength(1);
    expect(db.store.patch_update[0]).toMatchObject({
      status: "queued",
      fromVersion: "119.0",
      targetVersion: "121.0",
      attemptCount: 1,
    });

    const second = await runEffect(queuePatchPolicyUpdates(db, org, "policy-1", {}, now));

    expect(second).toMatchObject({ status: "ok", queuedDeviceIds: [] });
    expect(db.store.patch_update).toHaveLength(1);
  });

  it("notifies without queueing and defers a first attempt", async () => {
    const notifyDb = setup({ patch_policy: [policy({ action: "notify" })] });
    const notified = await runEffect(queuePatchPolicyUpdates(notifyDb, org, "policy-1", {}, now));

    expect(notified).toMatchObject({ status: "ok", queuedDeviceIds: [] });
    expect(notifyDb.store.patch_update[0]).toMatchObject({ status: "notified" });

    const deferDb = setup({
      patch_policy: [policy({ action: "defer", deferralDays: 3 })],
    });
    const deferred = await runEffect(queuePatchPolicyUpdates(deferDb, org, "policy-1", {}, now));

    expect(deferred).toMatchObject({ status: "ok", queuedDeviceIds: [] });
    expect(deferDb.store.patch_update[0]).toMatchObject({
      status: "deferred",
      deferUntil: new Date("2026-12-04T12:00:00.000Z"),
    });
  });

  it("refuses to queue when no installer reaches the target", async () => {
    const db = setup({ patch_policy: [policy({ targetVersion: "130.0" })] });

    const result = await runEffect(queuePatchPolicyUpdates(db, org, "policy-1", {}, now));

    expect(result).toHaveProperty("blocked");
    expect(db.store.patch_update).toHaveLength(0);
  });

  it("supports a dry run without writing", async () => {
    const db = setup();

    const result = await runEffect(
      queuePatchPolicyUpdates(db, org, "policy-1", { dryRun: true }, now),
    );

    expect(result).toMatchObject({
      status: "ok",
      result: { queued: 1, dryRun: true },
      queuedDeviceIds: [],
    });
    expect(db.store.patch_update).toHaveLength(0);
  });

  it("shows per-device policy status and resolves the winner", async () => {
    const db = setup({
      patch_policy: [
        policy(),
        policy({
          id: "policy-2",
          name: "Lower priority",
          targetVersion: "120.0",
          priority: -1,
        }),
      ],
      patch_policy_assignment: [assignment(), assignment({ patchPolicyId: "policy-2" })],
    });

    const status = await runEffect(devicePatchStatus(db, org, "device-1"));

    expect(status?.policies).toHaveLength(1);
    expect(status?.policies[0]).toMatchObject({
      policyId: "policy-1",
      state: "below-minimum",
    });
  });
});
