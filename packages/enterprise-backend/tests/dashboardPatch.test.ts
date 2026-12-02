import { Effect } from "effect";
import { describe, expect, it } from "vitest";
import type { DashboardQueryRequest } from "@mattrax/enterprise-domain";
import { runDashboardQueryBatch } from "../src/Dashboard/dashboardQuery.ts";
import { makeDb } from "./helpers.js";

const now = new Date("2026-12-01T12:00:00.000Z");
const org = "org-1";

const application = {
  id: "app-1",
  organizationId: org,
  name: "Google Chrome",
  platform: "apple",
  bundleId: "com.google.Chrome",
  version: "120.0",
  source: "manifest",
  availability: "available",
  createdAt: now,
  updatedAt: now,
};

const installer = {
  id: "installer-1",
  organizationId: org,
  applicationId: "app-1",
  platform: "apple",
  source: "manifest",
  bundleId: "com.google.Chrome",
  version: "121.0",
  priority: 1,
  createdAt: now,
  updatedAt: now,
};

const policy = {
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
  createdAt: now,
  updatedAt: now,
};

const assignment = {
  patchPolicyId: "policy-1",
  organizationId: org,
  targetType: "group",
  targetId: "group-1",
  mode: "include",
  createdAt: now,
};

const device = (id: string, name: string) => ({
  id,
  organizationId: org,
  proto: "apple",
  status: "enrolled",
  name,
  osEdition: "macOS",
  lastSeenAt: now,
  enrolledAt: now,
  inventoryUpdatedAt: now,
});

const inventory = (deviceId: string, version: string) => ({
  deviceId,
  organizationId: org,
  bundleId: "com.google.Chrome",
  name: "Google Chrome",
  version,
  hasUpdateAvailable: false,
  isManaged: true,
  lastReportedAt: now,
});

const setup = () =>
  makeDb({
    application: [application],
    application_installer: [installer],
    patch_policy: [policy],
    patch_policy_assignment: [assignment],
    group_device: [
      { groupId: "group-1", deviceId: "device-1", source: "manual" },
      { groupId: "group-1", deviceId: "device-2", source: "manual" },
    ],
    device: [device("device-1", "Mac One"), device("device-2", "Mac Two")],
    device_application: [inventory("device-1", "119.0"), inventory("device-2", "121.0")],
  });

const patchWidget = (overrides: Partial<DashboardQueryRequest> = {}): DashboardQueryRequest => ({
  dataset: "patch",
  query: { all: [] },
  ...overrides,
});

describe("dashboard patch dataset", () => {
  it("reports state buckets and title rows from the shared patch model", async () => {
    const { results } = await Effect.runPromise(
      runDashboardQueryBatch(setup(), org, [patchWidget()]),
    );
    const result = results[0]!;

    expect(result.total).toBe(2);
    expect(result.buckets).toEqual([
      { label: "Below minimum", value: 1 },
      { label: "Up to date", value: 1 },
    ]);
    expect(result.rows[0]).toMatchObject({
      name: "Google Chrome",
      status: "Below minimum",
      version: "121.0",
      deviceCount: 1,
    });
  });

  it("counts only devices matching the widget filter", async () => {
    const { results } = await Effect.runPromise(
      runDashboardQueryBatch(setup(), org, [
        patchWidget({ query: { all: [{ field: "name", op: "eq", value: "Mac One" }] } }),
      ]),
    );

    expect(results[0]).toMatchObject({
      total: 1,
      buckets: [{ label: "Below minimum", value: 1 }],
    });
  });

  it("groups titles by application and supports count-only stat cards", async () => {
    const { results } = await Effect.runPromise(
      runDashboardQueryBatch(setup(), org, [
        patchWidget({ groupBy: "application" }),
        patchWidget({ countOnly: true }),
      ]),
    );

    expect(results[0]?.buckets).toEqual([{ label: "Google Chrome", value: 2 }]);
    expect(results[1]).toEqual({ total: 2, buckets: [], rows: [] });
  });

  it("returns an empty projection when no patch policy applies", async () => {
    const db = setup();
    db.store.patch_policy_assignment = [];

    const { results } = await Effect.runPromise(runDashboardQueryBatch(db, org, [patchWidget()]));

    expect(results[0]).toEqual({ total: 0, buckets: [], rows: [] });
  });
});
