import { describe, expect, it } from "vitest";
import {
  catalogueDeviceStateCounts,
  catalogueUsageSummary,
  compareCatalogueDeviceVersions,
  deriveCatalogueDeviceState,
} from "./catalogueState.js";

const at = "2026-12-01T12:00:00.000Z";

describe("catalogue device state", () => {
  it("compares dotted versions numerically and refuses unparsable values", () => {
    expect(compareCatalogueDeviceVersions("7.2.10", "7.2.9")).toBe(1);
    expect(compareCatalogueDeviceVersions("7.2.5", "7.2.5.0")).toBe(0);
    expect(compareCatalogueDeviceVersions(null, "7.2.5")).toBeNull();
    expect(compareCatalogueDeviceVersions("unknown", "7.2.5")).toBeNull();
  });

  it("reports current, behind and unknown from inventory", () => {
    expect(
      deriveCatalogueDeviceState({ installedVersion: "7.2.5", targetVersion: "7.2.5" }),
    ).toMatchObject({ state: "current", behind: false });

    expect(
      deriveCatalogueDeviceState({ installedVersion: "7.2.4", targetVersion: "7.2.5" }),
    ).toMatchObject({
      state: "behind",
      behind: true,
      lastAttemptReason: null,
    });

    const missing = deriveCatalogueDeviceState({ targetVersion: "7.2.5" });
    expect(missing).toMatchObject({ state: "unknown", behind: false });
    expect(missing.lastAttemptReason).toContain("not reported");

    expect(
      deriveCatalogueDeviceState({ installedVersion: "7.2.5", targetVersion: null }),
    ).toMatchObject({ state: "unknown", behind: false });
  });

  it("prefers an in-flight or failed command over inventory", () => {
    expect(
      deriveCatalogueDeviceState({
        installedVersion: "7.2.4",
        targetVersion: "7.2.5",
        lastAttempt: { status: "queued", at },
      }),
    ).toMatchObject({ state: "updating", behind: true, lastAttemptAt: at });

    expect(
      deriveCatalogueDeviceState({
        installedVersion: "7.2.4",
        targetVersion: "7.2.5",
        lastAttempt: {
          status: "failed",
          resultStatus: "failed",
          resultDetail: "Package signature check failed",
          at,
        },
      }),
    ).toMatchObject({
      state: "failed",
      behind: true,
      lastAttemptAt: at,
      lastAttemptStatus: "failed",
      lastAttemptReason: "Package signature check failed",
    });
  });

  it("rolls counts and the tenant usage summary up by title and device", () => {
    const states = [
      {
        applicationId: "a",
        titleId: "zoom",
        methodId: "macos-pkg",
        applicationName: "Zoom",
        deviceId: "d1",
        deviceName: "D1",
        platform: "apple" as const,
        bundleId: "us.zoom.xos",
        installedVersion: "7.2.5",
        targetVersion: "7.2.5",
        state: "current" as const,
        behind: false,
        inventoryReportedAt: at,
        lastAttemptAt: null,
        lastAttemptStatus: null,
        lastAttemptReason: null,
      },
      {
        applicationId: "a",
        titleId: "zoom",
        methodId: "macos-pkg",
        applicationName: "Zoom",
        deviceId: "d2",
        deviceName: "D2",
        platform: "apple" as const,
        bundleId: "us.zoom.xos",
        installedVersion: "7.2.4",
        targetVersion: "7.2.5",
        state: "behind" as const,
        behind: true,
        inventoryReportedAt: at,
        lastAttemptAt: null,
        lastAttemptStatus: null,
        lastAttemptReason: null,
      },
    ];

    expect(catalogueDeviceStateCounts(states)).toMatchObject({
      total: 2,
      current: 1,
      behind: 1,
    });
    expect(catalogueUsageSummary(states)).toEqual({
      titlesTracked: 1,
      titlesBehind: 1,
      devicesTracked: 2,
      devicesBehind: 1,
    });
  });
});
