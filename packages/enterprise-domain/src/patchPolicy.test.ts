import { describe, expect, it } from "vitest";
import {
  effectivePatchTargetVersion,
  patchComplianceState,
  patchPolicyCapability,
  patchPolicyProblem,
  patchPolicyScopeApplies,
  patchTargetUnreachableDetail,
  planPatchUpdates,
  resolvePatchPoliciesForDevice,
  summarisePatchCompliance,
} from "./patchPolicy.js";

const policy = (overrides: Partial<Parameters<typeof patchPolicyProblem>[0]> = {}) => ({
  name: "Update Chrome",
  minimumVersion: "120.0",
  targetVersion: "121.0",
  action: "enforce",
  delivery: "automatic",
  deferralDays: 0,
  deadlineDays: 7,
  retryLimit: 2,
  ...overrides,
});

describe("patch policy validation", () => {
  it("accepts a bounded policy", () => {
    expect(patchPolicyProblem(policy())).toBeNull();
  });

  it("rejects a minimum above the target", () => {
    expect(patchPolicyProblem(policy({ minimumVersion: "122", targetVersion: "121" }))).toContain(
      "minimum version cannot be higher",
    );
  });

  it("allows an empty target so the newest installer can be followed", () => {
    expect(patchPolicyProblem(policy({ minimumVersion: null, targetVersion: null }))).toBeNull();
  });

  it("bounds the deferral, deadline and retries", () => {
    expect(patchPolicyProblem(policy({ deferralDays: -1 }))).toContain("deferral period");
    expect(patchPolicyProblem(policy({ deadlineDays: 0 }))).toContain("update deadline");
    expect(patchPolicyProblem(policy({ retryLimit: 99 }))).toContain("retry limit");
  });
});

describe("patch compliance", () => {
  const state = (input: Partial<Parameters<typeof patchComplianceState>[0]>) =>
    patchComplianceState({
      inventoryReported: true,
      applicationFound: true,
      version: "120.5",
      targetVersion: "121.0",
      minimumVersion: "120.0",
      ...input,
    });

  it("marks a version at the target current", () => {
    expect(state({ version: "121.0" })).toBe("current");
  });

  it("distinguishes an update from a policy minimum breach", () => {
    expect(state({ version: "120.5" })).toBe("update-available");
    expect(state({ version: "119.9" })).toBe("below-minimum");
  });

  it("treats a newer build as current unless downgrades are allowed", () => {
    expect(state({ version: "122.0" })).toBe("current");
    expect(state({ version: "122.0", allowDowngrade: true })).toBe("update-available");
  });

  it("uses the vendor update flag as an additional signal", () => {
    expect(state({ version: "121.0", hasUpdateAvailable: true })).toBe("update-available");
  });

  it("reports unknown, not-installed and patchUnknown honestly", () => {
    expect(state({ inventoryReported: false })).toBe("unknown");
    expect(state({ applicationFound: false })).toBe("not-installed");
    expect(state({ version: null })).toBe("unknown");
    expect(state({ version: null, patchUnknown: true })).toBe("update-available");
  });

  it("treats the newest installer as the target when none is pinned", () => {
    expect(effectivePatchTargetVersion({ installerVersions: ["1.2", "1.10", null] })).toBe("1.10");
    expect(effectivePatchTargetVersion({ targetVersion: "2.0", installerVersions: ["3.0"] })).toBe(
      "2.0",
    );
  });

  it("explains an unreachable target instead of promising the update", () => {
    expect(patchTargetUnreachableDetail("2.0", ["1.5"])).toContain("newest catalogue installer");
    expect(patchTargetUnreachableDetail("2.0", ["2.1"])).toBeNull();
    expect(patchTargetUnreachableDetail(null, [])).toBeNull();
  });

  it("counts every compliance state once", () => {
    expect(
      summarisePatchCompliance([
        "current",
        "current",
        "update-available",
        "below-minimum",
        "unknown",
        "not-installed",
      ]),
    ).toEqual({
      total: 6,
      current: 2,
      updateAvailable: 1,
      belowMinimum: 1,
      unknown: 1,
      notInstalled: 1,
      compliant: 2,
      nonCompliant: 4,
    });
  });
});

describe("patch policy scope and resolution", () => {
  const groupIds = new Set(["group-1"]);

  it("applies include/exclude semantics", () => {
    expect(
      patchPolicyScopeApplies([{ targetType: "group", targetId: "group-1", mode: "include" }], {
        deviceId: "device-1",
        groupIds,
      }),
    ).toBe(true);
    expect(
      patchPolicyScopeApplies(
        [
          { targetType: "group", targetId: "group-1", mode: "include" },
          { targetType: "device", targetId: "device-1", mode: "exclude" },
        ],
        { deviceId: "device-1", groupIds },
      ),
    ).toBe(false);
    expect(
      patchPolicyScopeApplies(
        [
          { targetType: "group", targetId: "group-1", mode: "exclude" },
          { targetType: "device", targetId: "device-1", mode: "include" },
        ],
        { deviceId: "device-1", groupIds },
      ),
    ).toBe(true);
  });

  it("chooses one policy per application by priority, then recency, then id", () => {
    const assignments = [{ targetType: "device", targetId: "device-1", mode: "include" }];
    const winners = resolvePatchPoliciesForDevice(
      [
        {
          id: "policy-b",
          applicationId: "app-1",
          priority: 1,
          updatedAt: "2026-01-01T00:00:00.000Z",
          enabled: true,
          assignments,
        },
        {
          id: "policy-a",
          applicationId: "app-1",
          priority: 2,
          updatedAt: "2025-01-01T00:00:00.000Z",
          enabled: true,
          assignments,
        },
        {
          id: "policy-c",
          applicationId: "app-2",
          priority: 0,
          updatedAt: "2025-01-01T00:00:00.000Z",
          enabled: false,
          assignments,
        },
      ],
      { deviceId: "device-1", groupIds },
    );

    expect(winners.map((entry) => entry.id)).toEqual(["policy-a"]);
  });
});

describe("patch update planning", () => {
  const now = new Date("2026-12-01T12:00:00.000Z");
  const candidates = [
    { deviceId: "device-1", state: "below-minimum" as const, reportedVersion: "1.0" },
    { deviceId: "device-2", state: "current" as const, reportedVersion: "2.0" },
  ];

  it("queues only devices that need an update", () => {
    expect(
      planPatchUpdates({
        policy: {
          action: "enforce",
          delivery: "automatic",
          deferralDays: 0,
          deadlineDays: 7,
          retryLimit: 2,
        },
        targetVersion: "2.0",
        candidates,
        now,
      }),
    ).toMatchObject([{ deviceId: "device-1", status: "queued", attemptCount: 1 }]);
  });

  it("notifies instead of queueing for notify and Self Service", () => {
    const notify = planPatchUpdates({
      policy: {
        action: "enforce",
        delivery: "automatic",
        deferralDays: 0,
        deadlineDays: 7,
        retryLimit: 2,
      },
      targetVersion: "2.0",
      candidates,
      now,
    });
    expect(notify[0]?.status).toBe("queued");

    expect(
      planPatchUpdates({
        policy: {
          action: "notify",
          delivery: "automatic",
          deferralDays: 0,
          deadlineDays: 7,
          retryLimit: 2,
        },
        targetVersion: "2.0",
        candidates,
        now,
      })[0]?.status,
    ).toBe("notified");

    expect(
      planPatchUpdates({
        policy: {
          action: "enforce",
          delivery: "self-service",
          deferralDays: 0,
          deadlineDays: 7,
          retryLimit: 2,
        },
        targetVersion: "2.0",
        candidates,
        now,
      })[0]?.status,
    ).toBe("notified");
  });

  it("defers a first attempt and queues once the window lapses", () => {
    const deferred = planPatchUpdates({
      policy: {
        action: "defer",
        delivery: "automatic",
        deferralDays: 3,
        deadlineDays: 7,
        retryLimit: 2,
      },
      targetVersion: "2.0",
      candidates,
      now,
    });

    expect(deferred[0]).toMatchObject({
      status: "deferred",
      deferUntil: new Date("2026-12-04T12:00:00.000Z"),
    });

    expect(
      planPatchUpdates({
        policy: {
          action: "defer",
          delivery: "automatic",
          deferralDays: 3,
          deadlineDays: 7,
          retryLimit: 2,
        },
        targetVersion: "2.0",
        candidates,
        existing: new Map([
          [
            "device-1",
            {
              status: "deferred" as const,
              deferUntil: "2026-12-01T11:00:00.000Z",
              attemptCount: 1,
            },
          ],
        ]),
        now,
      })[0],
    ).toMatchObject({ status: "queued", attemptCount: 2 });
  });

  it("retries an active update whose deadline passed", () => {
    const [plan] = planPatchUpdates({
      policy: {
        action: "enforce",
        delivery: "automatic",
        deferralDays: 0,
        deadlineDays: 7,
        retryLimit: 2,
      },
      targetVersion: "2.0",
      candidates,
      existing: new Map([
        [
          "device-1",
          {
            status: "queued" as const,
            deadline: "2026-11-30T12:00:00.000Z",
            attemptCount: 1,
          },
        ],
      ]),
      now,
    });

    expect(plan).toMatchObject({
      status: "queued",
      attemptCount: 2,
      reason: expect.stringContaining("deadline"),
    });
  });

  it("never duplicates an active update and honours the retry cap", () => {
    for (const status of ["notified", "queued"] as const)
      expect(
        planPatchUpdates({
          policy: {
            action: "enforce",
            delivery: "automatic",
            deferralDays: 0,
            deadlineDays: 7,
            retryLimit: 2,
          },
          targetVersion: "2.0",
          candidates,
          existing: new Map([["device-1", { status, attemptCount: 1 }]]),
          now,
        }),
      ).toHaveLength(0);

    expect(
      planPatchUpdates({
        policy: {
          action: "enforce",
          delivery: "automatic",
          deferralDays: 0,
          deadlineDays: 7,
          retryLimit: 1,
        },
        targetVersion: "2.0",
        candidates,
        existing: new Map([["device-1", { status: "failed" as const, attemptCount: 2 }]]),
        now,
      }),
    ).toHaveLength(0);
  });

  it("sets a deadline from the policy window", () => {
    const [plan] = planPatchUpdates({
      policy: {
        action: "enforce",
        delivery: "automatic",
        deferralDays: 0,
        deadlineDays: 5,
        retryLimit: 2,
      },
      targetVersion: "2.0",
      candidates,
      now,
    });

    expect(plan?.deadline.toISOString()).toBe("2026-12-06T12:00:00.000Z");
  });
});

describe("patch platform capability", () => {
  it("states what each platform can honestly do", () => {
    expect(patchPolicyCapability("apple").updateQueue).toBe("automatic");
    expect(patchPolicyCapability("win").detail).toContain("MSI");
    expect(patchPolicyCapability("android").updateQueue).toBe("managed-policy");
  });
});
