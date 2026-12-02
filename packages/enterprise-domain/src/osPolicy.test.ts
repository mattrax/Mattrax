import { describe, expect, it } from "vitest";
import {
  appleOsPolicyPlatform,
  appleOsUpdateMechanism,
  appleScheduleOsUpdatePayload,
  appleSoftwareUpdateEnforcementDeclaration,
  appleSoftwareUpdateEnforcementSupported,
  androidSystemUpdatePolicy,
  completeOsPolicy,
  countOsCompliance,
  deriveOsCompliance,
  formatAppleLocalDateTime,
  normalizeMinimumVersion,
  osPolicyDeferralEndsAt,
  osPolicyRuleFromConfiguration,
  osUpdateConfigurationFromRule,
  osUpdateConfigurationKind,
  parseOsUpdateConfiguration,
  parseOsUpdateConfigurationKind,
  unsupportedAppleOsPolicyFamily,
  windowsFeatureTargetBuild,
  windowsFeatureTargetDeviceStatus,
  windowsFeatureTargetProgress,
  windowsFeatureTargetVersionBuckets,
  windowsOsUpdatePolicyNodes,
  windowsUpdatePolicyProblem,
  windowsUpdateSettingsDefaultsForRule,
  windowsUpdateSettingsPayload,
  resolveWindowsUpdateSettings,
  WINDOWS_UPDATE_CONFIGURATION_KIND,
  DEFAULT_WINDOWS_UPDATE_SETTINGS,
} from "./index.js";
import type { MacOsUpdateCatalog, OsPolicyRule } from "./index.js";

const now = new Date("2026-11-20T12:00:00.000Z");

const release = (version: string) => ({
  version,
  releaseDate: null,
  securityInfoUrl: null,
  activelyExploited: false,
});

const catalog: MacOsUpdateCatalog = {
  updateHash: null,
  majors: [
    {
      major: 15,
      label: "macOS 15",
      latest: release("15.1"),
      releases: [release("15.1"), release("15.0")],
    },
    {
      major: 14,
      label: "macOS 14",
      latest: release("14.7"),
      releases: [release("14.7"), release("14.6")],
    },
    {
      major: 13,
      label: "macOS 13",
      latest: release("13.7"),
      releases: [release("13.7")],
    },
  ],
};

const rule = (input: Partial<OsPolicyRule> & Pick<OsPolicyRule, "platform">): OsPolicyRule => ({
  minimumVersion: null,
  enforcement: "warn",
  deferralDays: 0,
  updatedAt: new Date("2026-11-01T00:00:00.000Z"),
  ...input,
});

const mac = (osVersion: string) => ({
  proto: "apple",
  osVersion,
  osEdition: "macOS",
  model: "Mac14,2",
});

const iphone = (osVersion: string) => ({
  proto: "apple",
  osVersion,
  osEdition: "iOS",
  model: "iPhone15,2",
});

const ipad = (osVersion: string) => ({
  proto: "apple",
  osVersion,
  osEdition: "iPadOS",
  model: "iPad14,1",
});

describe("normalizeMinimumVersion", () => {
  it("accepts dotted versions and platform labels", () => {
    expect(normalizeMinimumVersion("14.6")).toBe("14.6");
    expect(normalizeMinimumVersion("  macOS 14.6 ")).toBe("14.6");
    expect(normalizeMinimumVersion("Windows 10.0.22631")).toBe("10.0.22631");
    expect(normalizeMinimumVersion("Android 14")).toBe("14");
  });

  it("rejects marketing names and partial input", () => {
    expect(normalizeMinimumVersion("Sonoma")).toBeNull();
    expect(normalizeMinimumVersion("15.0 Beta")).toBeNull();
    expect(normalizeMinimumVersion("")).toBeNull();
    expect(normalizeMinimumVersion("0.1")).toBeNull();
  });
});

describe("deriveOsCompliance", () => {
  it("reports a macOS device on the newest release as compliant", () => {
    const info = deriveOsCompliance(
      mac("15.1"),
      [rule({ platform: "macos", minimumVersion: "15.0", enforcement: "warn" })],
      catalog,
      { now },
    );

    expect(info.status).toBe("compliant");
    expect(info.reason).toBe("up_to_date");
    expect(info.updateKnowledge).toBe("known");
    expect(info.minimumVersion).toBe("15.0");
  });

  it("reports a macOS security release as an update", () => {
    const info = deriveOsCompliance(
      mac("15.0"),
      [rule({ platform: "macos", minimumVersion: "15.0" })],
      catalog,
      { now },
    );

    expect(info.status).toBe("update-available");
    expect(info.reason).toBe("update_available");
    expect(info.targetVersion).toBe("15.1");
  });

  it("reports below-minimum before looking at the feed", () => {
    const info = deriveOsCompliance(
      mac("14.6"),
      [rule({ platform: "macos", minimumVersion: "15.0", enforcement: "enforce" })],
      catalog,
      { now },
    );

    expect(info.status).toBe("below-minimum");
    expect(info.reason).toBe("below_minimum");
    expect(info.enforced).toBe(true);
    expect(info.targetVersion).toBe("15.0");
  });

  it("treats an active deferral as update-available, not compliant", () => {
    const policy = rule({
      platform: "macos",
      minimumVersion: "15.0",
      enforcement: "enforce",
      deferralDays: 7,
      updatedAt: new Date("2026-11-15T12:00:00.000Z"),
    });

    const during = deriveOsCompliance(mac("14.6"), [policy], catalog, { now });

    expect(during.status).toBe("update-available");
    expect(during.reason).toBe("deferral_active");
    expect(during.enforced).toBe(false);
    expect(during.deferralEndsAt).toBe("2026-11-22T12:00:00.000Z");
  });

  it("ends the deferral exactly at the deadline", () => {
    const policy = rule({
      platform: "macos",
      minimumVersion: "15.0",
      enforcement: "enforce",
      deferralDays: 7,
      updatedAt: new Date("2026-11-01T00:00:00.000Z"),
    });

    expect(osPolicyDeferralEndsAt(policy)?.toISOString()).toBe("2026-11-08T00:00:00.000Z");

    const before = deriveOsCompliance(mac("14.6"), [policy], catalog, {
      now: new Date("2026-11-07T23:59:59.999Z"),
    });

    const at = deriveOsCompliance(mac("14.6"), [policy], catalog, {
      now: new Date("2026-11-08T00:00:00.000Z"),
    });

    expect(before.reason).toBe("deferral_active");
    expect(at.reason).toBe("below_minimum");
  });

  it("never treats an unknown version as compliant", () => {
    const rules = [rule({ platform: "macos", minimumVersion: "14.0" })];

    expect(
      deriveOsCompliance({ proto: "apple", osEdition: "macOS" }, rules, catalog, { now }),
    ).toMatchObject({
      status: "unknown",
      reason: "version_unknown",
      updateKnowledge: "unknown",
    });

    expect(deriveOsCompliance(mac("Sonoma"), rules, catalog, { now })).toMatchObject({
      status: "unknown",
      reason: "version_unknown",
    });
  });

  it("keeps macOS unknown when the feed is unavailable, even above the minimum", () => {
    const info = deriveOsCompliance(
      mac("14.6"),
      [rule({ platform: "macos", minimumVersion: "14.0" })],
      null,
      { now },
    );

    expect(info.status).toBe("unknown");
    expect(info.reason).toBe("feed_unavailable");
  });

  it("does not apply a macOS minimum to iOS", () => {
    const info = deriveOsCompliance(
      iphone("18.1"),
      [rule({ platform: "macos", minimumVersion: "99.0", enforcement: "enforce" })],
      catalog,
      { now },
    );

    // iOS is covered now, but it has its own rule; a macOS rule never leaks.
    expect(info.status).toBe("unknown");
    expect(info.reason).toBe("policy_not_configured");
    expect(info.platform).toBe("ios");
    expect(info.minimumVersion).toBeNull();
  });

  it("compares iOS and iPadOS against their own minimums", () => {
    const rules = [
      rule({ platform: "ios", minimumVersion: "18.0", enforcement: "warn" }),
      rule({ platform: "ipados", minimumVersion: "18.0", enforcement: "enforce" }),
    ];

    expect(deriveOsCompliance(iphone("17.6"), rules, catalog, { now })).toMatchObject({
      status: "below-minimum",
      reason: "below_minimum",
      platform: "ios",
      targetVersion: "18.0",
      enforced: false,
    });

    expect(deriveOsCompliance(ipad("17.6"), rules, catalog, { now })).toMatchObject({
      status: "below-minimum",
      platform: "ipados",
      enforced: true,
    });

    expect(deriveOsCompliance(ipad("18.1"), rules, catalog, { now })).toMatchObject({
      status: "compliant",
      reason: "up_to_date_minimum_only",
      updateKnowledge: "unknown",
    });
  });

  it("reports a DDM-pending iOS update even above the minimum", () => {
    const info = deriveOsCompliance(
      { ...iphone("18.0"), osUpdatePendingVersion: "18.2", osUpdateInstallState: "downloading" },
      [rule({ platform: "ios", minimumVersion: "18.0", enforcement: "enforce" })],
      catalog,
      { now },
    );

    expect(info).toMatchObject({
      status: "update-available",
      reason: "ddm_update_pending",
      currentVersion: "18.0",
      targetVersion: "18.2",
      latestVersion: "18.2",
      updateKnowledge: "known",
    });
  });

  it("reports an install in progress without a pending version", () => {
    const info = deriveOsCompliance(
      { ...ipad("18.1"), osUpdateInstallState: "installing" },
      [rule({ platform: "ipados", minimumVersion: "18.0", enforcement: "warn" })],
      catalog,
      { now },
    );

    expect(info).toMatchObject({ status: "update-available", reason: "ddm_update_pending" });
  });

  it("does not let a pending DDM update bypass policy state", () => {
    const device = {
      ...iphone("18.0"),
      osUpdatePendingVersion: "18.2",
      osUpdateInstallState: "downloading",
    };

    expect(deriveOsCompliance(device, [], catalog, { now })).toMatchObject({
      status: "unknown",
      reason: "policy_not_configured",
    });

    expect(
      deriveOsCompliance(
        device,
        [rule({ platform: "ios", minimumVersion: "18.0", enforcement: "off" })],
        catalog,
        { now },
      ),
    ).toMatchObject({ status: "unknown", reason: "policy_off" });

    // A warning rule is still a configured policy, so the pending update is
    // reported; it just does not change the device.
    expect(
      deriveOsCompliance(
        device,
        [rule({ platform: "ios", minimumVersion: "18.0", enforcement: "warn" })],
        catalog,
        { now },
      ),
    ).toMatchObject({ status: "update-available", reason: "ddm_update_pending" });
  });

  it("marks tvOS, watchOS and visionOS explicitly unsupported", () => {
    for (const osEdition of ["tvOS", "watchOS", "visionOS"]) {
      const info = deriveOsCompliance(
        { proto: "apple", osEdition, osVersion: "26.0", model: "Unknown" },
        [],
        catalog,
        { now },
      );

      expect(info.status).toBe("unknown");
      expect(info.reason).toBe("platform_unsupported");
      expect(info.platform).toBeNull();
    }
  });

  it("detects Apple families from the edition and the model fallback", () => {
    expect(appleOsPolicyPlatform(iphone("18.1"))).toBe("ios");
    expect(appleOsPolicyPlatform(ipad("18.1"))).toBe("ipados");
    expect(appleOsPolicyPlatform(mac("15.1"))).toBe("macos");
    expect(appleOsPolicyPlatform({ proto: "apple", osVersion: "18.1", model: "iPhone15,2" })).toBe(
      "ios",
    );
    expect(unsupportedAppleOsPolicyFamily({ osEdition: "visionOS" })).toBe("visionos");
    expect(unsupportedAppleOsPolicyFamily({ osEdition: "iPadOS" })).toBeNull();
  });

  it("compares Windows only against the configured minimum", () => {
    const rules = [rule({ platform: "windows", minimumVersion: "10.0.22631" })];
    const device = { proto: "win", osVersion: "10.0.22631.4460" };

    const compliant = deriveOsCompliance(device, rules, catalog, { now });

    expect(compliant).toMatchObject({
      status: "compliant",
      reason: "up_to_date_minimum_only",
      updateKnowledge: "unknown",
    });

    expect(
      deriveOsCompliance({ proto: "win", osVersion: "10.0.19045" }, rules, catalog, { now }),
    ).toMatchObject({ status: "below-minimum", reason: "below_minimum" });
  });

  it("has nothing to report for Windows without a minimum", () => {
    expect(
      deriveOsCompliance({ proto: "win", osVersion: "10.0.22631" }, [], catalog, { now }),
    ).toMatchObject({ status: "unknown", reason: "policy_not_configured" });

    expect(
      deriveOsCompliance(
        { proto: "win", osVersion: "10.0.22631" },
        [rule({ platform: "windows", minimumVersion: "10.0.22631", enforcement: "off" })],
        catalog,
        { now },
      ),
    ).toMatchObject({ status: "unknown", reason: "policy_off" });
  });

  it("compares Android against its own minimum", () => {
    const rules = [rule({ platform: "android", minimumVersion: "15" })];

    expect(
      deriveOsCompliance({ proto: "android", osVersion: "14" }, rules, catalog, { now }),
    ).toMatchObject({
      status: "below-minimum",
    });

    expect(
      deriveOsCompliance({ proto: "android", osVersion: "15" }, rules, catalog, { now }),
    ).toMatchObject({
      status: "compliant",
      reason: "up_to_date_minimum_only",
    });
  });
});

describe("countOsCompliance", () => {
  it("weights every status and counts enforced non-compliance", () => {
    const rules = [
      rule({ platform: "macos", minimumVersion: "15.0", enforcement: "enforce" }),
      rule({ platform: "windows", minimumVersion: "10.0.22631" }),
    ];

    const counts = countOsCompliance([
      deriveOsCompliance(mac("15.1"), rules, catalog, { now }),
      deriveOsCompliance(mac("14.6"), rules, catalog, { now }),
      deriveOsCompliance({ proto: "win", osVersion: "10.0.19045" }, rules, catalog, { now }),
      deriveOsCompliance({ proto: "win", osVersion: "10.0.22631" }, rules, catalog, { now }),
      deriveOsCompliance({ proto: "android", osVersion: "14" }, rules, catalog, { now }),
      deriveOsCompliance({ proto: "apple", osEdition: "iOS", osVersion: "18" }, rules, catalog, {
        now,
      }),
    ]);

    expect(counts).toEqual({
      total: 6,
      compliant: 2,
      updateAvailable: 0,
      belowMinimum: 2,
      deferred: 0,
      unknown: 2,
      enforcedBelowMinimum: 1,
    });
  });
});

describe("policy remediation payloads", () => {
  it("generates a Windows update ring only when enforcing", () => {
    expect(windowsOsUpdatePolicyNodes(rule({ platform: "windows", enforcement: "warn" }))).toEqual(
      [],
    );

    const nodes = windowsOsUpdatePolicyNodes(
      rule({
        platform: "windows",
        enforcement: "enforce",
        minimumVersion: "10.0.22631",
        deferralDays: 10,
      }),
    );

    expect(nodes.map((node) => node.omaUri)).toEqual([
      "./Device/Vendor/MSFT/Policy/Config/Update/AllowAutoUpdate",
      "./Device/Vendor/MSFT/Policy/Config/Update/DeferQualityUpdatesPeriodInDays",
      "./Device/Vendor/MSFT/Policy/Config/Update/DeferFeatureUpdatesPeriodInDays",
      "./Device/Vendor/MSFT/Policy/Config/Update/ConfigureDeadlineForQualityUpdates",
      "./Device/Vendor/MSFT/Policy/Config/Update/ConfigureDeadlineGracePeriod",
    ]);
    expect(nodes.some((node) => node.omaUri.includes("TargetReleaseVersion"))).toBe(false);
  });

  it("resolves a scoped Windows ring from policy configurations", () => {
    const defaults = windowsUpdateSettingsDefaultsForRule(
      rule({ platform: "windows", enforcement: "enforce", deferralDays: 7 }),
    );
    const payload = {
      ...windowsUpdateSettingsPayload(defaults),
      featureTargetVersion: "24H2",
      featureTargetProduct: "Windows 11",
      featureDeferralDays: 3,
      qualityDeferralDays: 1,
    };

    const resolved = resolveWindowsUpdateSettings(defaults, [
      { kind: "mttx.windows.laps", data: {} },
      { kind: WINDOWS_UPDATE_CONFIGURATION_KIND, data: payload },
    ]);

    expect(resolved).toMatchObject({
      qualityDeferralDays: 1,
      featureDeferralDays: 3,
      featureTargetVersion: "24H2",
      featureTargetProduct: "Windows 11",
    });

    const fallback = resolveWindowsUpdateSettings(defaults, [
      { kind: WINDOWS_UPDATE_CONFIGURATION_KIND, data: { qualityDeferralDays: "bad" } },
    ]);
    expect(fallback).toEqual(defaults);

    // A window that has since ended is normal, not a malformed ring: the
    // scoped ring must keep applying and simply stop expediting.
    const expired = resolveWindowsUpdateSettings(defaults, [
      {
        kind: WINDOWS_UPDATE_CONFIGURATION_KIND,
        data: {
          ...payload,
          expediteKbId: "KB5040442",
          expediteStartsAt: "2026-10-01T00:00:00.000Z",
          expediteEndsAt: "2026-10-02T00:00:00.000Z",
          expediteDeadlineDays: 1,
        },
      },
    ]);

    expect(expired.featureTargetVersion).toBe("24H2");
    expect(expired.expedite?.kbId).toBe("KB5040442");
  });

  it("seeds the Windows card from a legacy ring without changing delivery", () => {
    const legacyRule = rule({
      platform: "windows",
      enforcement: "enforce",
      deferralDays: 7,
    });
    const seeded = windowsUpdateSettingsDefaultsForRule(legacyRule);

    expect(seeded).toMatchObject({
      qualityDeferralDays: 7,
      qualityDeadlineDays: 7,
      featureDeferralDays: 7,
      featureDeadlineDays: 0,
    });
    const legacyNodes = windowsOsUpdatePolicyNodes(legacyRule, null, now);
    const seededNodes = windowsOsUpdatePolicyNodes(legacyRule, seeded, now);

    // The seeded card may add the explicit driver node, but every deferral
    // and deadline from the legacy ring must survive the first save.
    for (const node of legacyNodes)
      expect(seededNodes.find((entry) => entry.omaUri === node.omaUri)?.value).toBe(node.value);
  });

  it("delivers a feature target, driver policy and deadlines when configured", () => {
    const settings = {
      ...DEFAULT_WINDOWS_UPDATE_SETTINGS,
      qualityDeferralDays: 5,
      qualityDeadlineDays: 3,
      featureTargetVersion: "24H2",
      featureTargetProduct: "Windows 11",
      featureDeferralDays: 10,
      featureDeadlineDays: 7,
      driverMode: "defer" as const,
    };

    const nodes = windowsOsUpdatePolicyNodes(
      rule({ platform: "windows", enforcement: "enforce" }),
      settings,
      now,
    );
    const byUri = new Map(nodes.map((node) => [node.omaUri, node]));

    expect(byUri.get("./Device/Vendor/MSFT/Policy/Config/Update/TargetReleaseVersion")).toEqual({
      omaUri: "./Device/Vendor/MSFT/Policy/Config/Update/TargetReleaseVersion",
      value: "24H2",
      format: "chr",
    });
    expect(byUri.get("./Device/Vendor/MSFT/Policy/Config/Update/ProductVersion")?.value).toBe(
      "Windows 11",
    );
    expect(
      byUri.get("./Device/Vendor/MSFT/Policy/Config/Update/ConfigureDeadlineForFeatureUpdates")
        ?.value,
    ).toBe("7");
    expect(
      byUri.get(
        "./Device/Vendor/MSFT/Policy/Config/Update/ConfigureDeadlineGracePeriodForFeatureUpdates",
      )?.value,
    ).toBe("0");
    expect(
      byUri.get("./Device/Vendor/MSFT/Policy/Config/Update/ExcludeWUDriversInQualityUpdate")?.value,
    ).toBe("1");
    expect(nodes.filter((node) => node.omaUri.endsWith("AllowAutoUpdate"))).toHaveLength(1);
  });

  it("holds a feature rollout until its start date", () => {
    const settings = {
      ...DEFAULT_WINDOWS_UPDATE_SETTINGS,
      featureRolloutStartAt: new Date("2026-12-01T00:00:00.000Z"),
    };

    const early = new Map(
      windowsOsUpdatePolicyNodes(
        rule({ platform: "windows", enforcement: "enforce" }),
        settings,
        now,
      ).map((node) => [node.omaUri, node.value]),
    );

    expect(early.get("./Device/Vendor/MSFT/Policy/Config/Update/PauseFeatureUpdates")).toBe("1");
    expect(
      early.get("./Device/Vendor/MSFT/Policy/Config/Update/PauseFeatureUpdatesStartTime"),
    ).toBe("2026-11-20");

    const after = new Map(
      windowsOsUpdatePolicyNodes(
        rule({ platform: "windows", enforcement: "enforce" }),
        settings,
        new Date("2026-12-02T00:00:00.000Z"),
      ).map((node) => [node.omaUri, node.value]),
    );

    expect(after.get("./Device/Vendor/MSFT/Policy/Config/Update/PauseFeatureUpdates")).toBe("0");
  });

  it("accelerates the quality ring only while an expedite window is active", () => {
    const settings = {
      ...DEFAULT_WINDOWS_UPDATE_SETTINGS,
      qualityDeferralDays: 20,
      qualityPauseUntil: new Date("2026-11-30T00:00:00.000Z"),
      expedite: {
        kbId: "KB5040442",
        startsAt: new Date("2026-11-19T00:00:00.000Z"),
        endsAt: new Date("2026-11-25T00:00:00.000Z"),
        deadlineDays: 0,
      },
    };

    const active = new Map(
      windowsOsUpdatePolicyNodes(
        rule({ platform: "windows", enforcement: "enforce", deferralDays: 5 }),
        settings,
        now,
      ).map((node) => [node.omaUri, node.value]),
    );

    expect(
      active.get("./Device/Vendor/MSFT/Policy/Config/Update/DeferQualityUpdatesPeriodInDays"),
    ).toBe("0");
    expect(active.get("./Device/Vendor/MSFT/Policy/Config/Update/PauseQualityUpdates")).toBe("0");
    expect(
      active.get("./Device/Vendor/MSFT/Policy/Config/Update/ConfigureDeadlineGracePeriod"),
    ).toBe("0");

    const expired = new Map(
      windowsOsUpdatePolicyNodes(
        rule({ platform: "windows", enforcement: "enforce", deferralDays: 5 }),
        settings,
        new Date("2026-12-01T00:00:00.000Z"),
      ).map((node) => [node.omaUri, node.value]),
    );

    expect(
      expired.get("./Device/Vendor/MSFT/Policy/Config/Update/DeferQualityUpdatesPeriodInDays"),
    ).toBe("20");
  });

  it("maps feature release markers to a build and reports unknown honestly", () => {
    expect(windowsFeatureTargetBuild("Windows 11", "24H2")).toBe("10.0.26100");
    expect(windowsFeatureTargetBuild("11", "23H2")).toBe("10.0.22631");
    expect(windowsFeatureTargetBuild("Windows 10", "22H2")).toBe("10.0.19045");
    expect(windowsFeatureTargetBuild("Windows 11", "99H9")).toBeNull();
    expect(windowsFeatureTargetBuild(null, "10.0.26100")).toBe("10.0.26100");

    const progress = windowsFeatureTargetProgress(
      [
        { osBuild: "26100.1742", osVersion: "10.0.26100", count: 3 },
        { osBuild: "22631.4890", osVersion: "10.0.22631", count: 2 },
        { osBuild: null, osVersion: null, count: 1 },
      ],
      { featureTargetProduct: "Windows 11", featureTargetVersion: "24H2" },
    );

    expect(progress).toEqual({
      targetVersion: "24H2",
      targetProduct: "Windows 11",
      minimumBuild: "10.0.26100",
      reached: 3,
      below: 2,
      unknown: 1,
    });

    expect(
      windowsFeatureTargetProgress([{ osBuild: "22631.4890", osVersion: "10.0.22631", count: 4 }], {
        featureTargetProduct: "Windows 11",
        featureTargetVersion: "99H9",
      }),
    ).toEqual({
      targetVersion: "99H9",
      targetProduct: "Windows 11",
      minimumBuild: null,
      reached: 0,
      below: 0,
      unknown: 4,
    });
  });

  it("reads Windows inventory builds without treating the naked build as a version", () => {
    const progress = windowsFeatureTargetProgress(
      [
        { osVersion: "10.0.22631", osBuild: "22631.4890", count: 5 },
        { osVersion: "10.0.26100", osBuild: "26100.1742", count: 1 },
      ],
      { featureTargetProduct: "Windows 11", featureTargetVersion: "24H2" },
    );

    expect(progress).toEqual({
      targetVersion: "24H2",
      targetProduct: "Windows 11",
      minimumBuild: "10.0.26100",
      reached: 1,
      below: 5,
      unknown: 0,
    });

    // A naked build is not a product version; without osVersion it is unknown.
    expect(
      windowsFeatureTargetProgress([{ osBuild: "26100.1742", count: 2 }], {
        featureTargetProduct: "Windows 11",
        featureTargetVersion: "24H2",
      }),
    ).toMatchObject({ reached: 0, below: 0, unknown: 2 });
  });

  it("groups a ring's devices by reported version and status", () => {
    const settings = {
      featureTargetProduct: "Windows 11",
      featureTargetVersion: "24H2",
    };
    const devices = [
      { osVersion: "10.0.26100", osBuild: "26100.1742", count: 2 },
      { osVersion: "10.0.22631", osBuild: "22631.4890", count: 3 },
      { osVersion: "10.0.22631", osBuild: "22631.4890", count: 1 },
      { osVersion: null, osBuild: null, count: 1 },
    ];

    expect(windowsFeatureTargetDeviceStatus(devices[0]!, settings)).toBe("reached");
    expect(windowsFeatureTargetDeviceStatus(devices[1]!, settings)).toBe("below");
    expect(windowsFeatureTargetDeviceStatus(devices[3]!, settings)).toBe("unknown");

    expect(windowsFeatureTargetVersionBuckets(devices, settings)).toEqual([
      { version: "10.0.26100", status: "reached", count: 2 },
      { version: "10.0.22631", status: "below", count: 4 },
      { version: null, status: "unknown", count: 1 },
    ]);
  });

  it("rejects target, pause and expedite combinations that cannot be delivered", () => {
    const base = DEFAULT_WINDOWS_UPDATE_SETTINGS;

    expect(windowsUpdatePolicyProblem(base, now)).toBeUndefined();
    expect(windowsUpdatePolicyProblem({ ...base, featureTargetVersion: "24H2" }, now)).toContain(
      "version and product",
    );
    expect(
      windowsUpdatePolicyProblem(
        {
          ...base,
          featureTargetVersion: "24H2",
          featureTargetProduct: "Windows 11",
          qualityPauseUntil: new Date(now.getTime() + 36 * 24 * 60 * 60 * 1000),
        },
        now,
      ),
    ).toContain("35 days");
    expect(
      windowsUpdatePolicyProblem(
        {
          ...base,
          expedite: {
            kbId: "5040442",
            startsAt: now,
            endsAt: new Date(now.getTime() + 24 * 60 * 60 * 1000),
            deadlineDays: 1,
          },
        },
        now,
      ),
    ).toContain("KB number");
  });

  it("only sets the Android system update policy when enforcing", () => {
    expect(
      androidSystemUpdatePolicy(rule({ platform: "android", enforcement: "warn" })),
    ).toBeNull();

    expect(
      androidSystemUpdatePolicy(rule({ platform: "android", enforcement: "enforce" })),
    ).toEqual({ type: "AUTO" });
  });

  it("builds an Apple ScheduleOSUpdate payload with a bounded deferral count", () => {
    expect(appleScheduleOsUpdatePayload({ installAction: "InstallASAP", now })).toEqual({
      Updates: [{ InstallAction: "InstallASAP" }],
    });

    expect(
      appleScheduleOsUpdatePayload({
        installAction: "InstallLater",
        deadline: new Date("2026-11-25T12:00:00.000Z"),
        now,
      }),
    ).toEqual({ Updates: [{ InstallAction: "InstallLater", MaxUserDeferrals: 5 }] });

    expect(
      appleScheduleOsUpdatePayload({
        installAction: "InstallLater",
        productKey: " 041-00000 ",
        now,
      }),
    ).toEqual({
      Updates: [{ InstallAction: "InstallLater", ProductKey: "041-00000" }],
    });
  });
});

describe("Apple DDM software-update enforcement", () => {
  const enforced = rule({
    platform: "ios",
    minimumVersion: "18.1",
    enforcement: "enforce",
    deferralDays: 7,
    updatedAt: new Date("2026-11-15T12:00:00.000Z"),
  });

  it("compiles the target version and deferral deadline", () => {
    expect(appleSoftwareUpdateEnforcementDeclaration(enforced)).toEqual({
      Type: "com.apple.configuration.softwareupdate.enforcement.specific",
      Payload: {
        TargetOSVersion: "18.1",
        TargetLocalDateTime: "2026-11-22T12:00:00",
      },
    });
  });

  it("uses the save time when there is no deferral and omits warn/off", () => {
    expect(
      appleSoftwareUpdateEnforcementDeclaration({
        ...enforced,
        deferralDays: 0,
      })?.Payload.TargetLocalDateTime,
    ).toBe("2026-11-15T12:00:00");

    expect(
      appleSoftwareUpdateEnforcementDeclaration({ ...enforced, enforcement: "warn" }),
    ).toBeNull();
    expect(
      appleSoftwareUpdateEnforcementDeclaration({ ...enforced, minimumVersion: null }),
    ).toBeNull();
    expect(appleSoftwareUpdateEnforcementDeclaration(null)).toBeNull();
  });

  it("carries an optional details URL and formats without a zone", () => {
    expect(
      appleSoftwareUpdateEnforcementDeclaration(enforced, {
        detailsUrl: " https://example.test/it ",
      })?.Payload.DetailsURL,
    ).toBe("https://example.test/it");
    expect(formatAppleLocalDateTime(new Date("2026-11-22T12:34:56.789Z"))).toBe(
      "2026-11-22T12:34:56",
    );
  });

  it("only considers the declaration available from the documented OS versions", () => {
    expect(appleSoftwareUpdateEnforcementSupported(iphone("16.7"))).toBe(false);
    expect(appleSoftwareUpdateEnforcementSupported(iphone("17.0"))).toBe(true);
    expect(appleSoftwareUpdateEnforcementSupported(ipad("17.4"))).toBe(true);
    expect(appleSoftwareUpdateEnforcementSupported({ proto: "apple", osEdition: "iOS" })).toBe(
      false,
    );
  });

  it("chooses DDM only for an enforcing rule and names every fallback", () => {
    const enforcing = rule({ platform: "ios", minimumVersion: "18.0", enforcement: "enforce" });
    const warning = rule({ platform: "ios", minimumVersion: "18.0", enforcement: "warn" });
    const macEnforcing = rule({
      platform: "macos",
      minimumVersion: "15.0",
      enforcement: "enforce",
    });

    expect(appleOsUpdateMechanism({ device: iphone("18.1"), rule: enforcing })).toBe(
      "ddm-software-update",
    );
    // No declaration is compiled for warn/off/absent rules, so a 17+ phone has
    // no command path and must not be offered Apply.
    expect(appleOsUpdateMechanism({ device: iphone("18.1"), rule: warning })).toBeNull();
    expect(appleOsUpdateMechanism({ device: iphone("18.1") })).toBeNull();
    // Below 17 the declaration does not exist; the command is the only path.
    expect(appleOsUpdateMechanism({ device: iphone("16.7"), rule: enforcing })).toBe(
      "schedule-os-update",
    );
    expect(
      appleOsUpdateMechanism({
        device: iphone("18.1"),
        rule: enforcing,
        declarationMode: "legacy",
      }),
    ).toBe("schedule-os-update");
    // BYOD is unsupervised and has neither path.
    expect(
      appleOsUpdateMechanism({
        device: iphone("18.1"),
        rule: enforcing,
        enrollmentMode: "user",
      }),
    ).toBeNull();
    // macOS keeps the manual command under warn, but Apple removed it in 27.
    expect(appleOsUpdateMechanism({ device: mac("15.1"), rule: macEnforcing })).toBe(
      "ddm-software-update",
    );
    expect(
      appleOsUpdateMechanism({
        device: mac("15.1"),
        rule: rule({ platform: "macos", minimumVersion: "15.0", enforcement: "warn" }),
      }),
    ).toBe("schedule-os-update");
    expect(appleOsUpdateMechanism({ device: mac("27.0"), rule: macEnforcing })).toBe(
      "ddm-software-update",
    );
    expect(
      appleOsUpdateMechanism({
        device: mac("27.0"),
        rule: rule({ platform: "macos", minimumVersion: "26.0", enforcement: "warn" }),
      }),
    ).toBeNull();
    expect(appleOsUpdateMechanism({ device: { proto: "win" } })).toBeNull();
  });
});

describe("completeOsPolicy", () => {
  it("fills every platform with an inert default", () => {
    const completed = completeOsPolicy([rule({ platform: "macos", minimumVersion: "14.6" })]);

    expect(completed.map((entry) => entry.platform)).toEqual([
      "macos",
      "ios",
      "ipados",
      "windows",
      "android",
    ]);
    expect(completed[0]?.minimumVersion).toBe("14.6");
    expect(completed[1]?.enforcement).toBe("off");
    expect(completed[2]?.minimumVersion).toBeNull();
  });
});

describe("OS update policy configuration", () => {
  it("names one kind per platform and round-trips it", () => {
    const expected = {
      macos: "mttx.apple.osUpdate.macos",
      ios: "mttx.apple.osUpdate.ios",
      ipados: "mttx.apple.osUpdate.ipados",
      windows: "mttx.windows.osUpdate",
      android: "mttx.android.osUpdate",
    } as const;

    for (const [platform, kind] of Object.entries(expected)) {
      expect(osUpdateConfigurationKind(platform as keyof typeof expected)).toBe(kind);
      expect(parseOsUpdateConfigurationKind(kind)).toBe(platform);
    }

    expect(parseOsUpdateConfigurationKind("mttx.apple.device")).toBeNull();
  });

  it("rejects an invalid rule instead of guessing", () => {
    expect(
      parseOsUpdateConfiguration({
        minimumVersion: "Sonoma",
        enforcement: "warn",
        deferralDays: 0,
      }),
    ).toEqual({ ok: false });
    expect(
      parseOsUpdateConfiguration({ minimumVersion: null, enforcement: "enforce", deferralDays: 0 }),
    ).toEqual({ ok: false });
    expect(
      parseOsUpdateConfiguration({ minimumVersion: "15.0", enforcement: "warn", deferralDays: 366 }),
    ).toEqual({ ok: false });
    expect(
      parseOsUpdateConfiguration({
        minimumVersion: "macOS 15.0",
        enforcement: "warn",
        deferralDays: 7,
      }),
    ).toEqual({
      ok: true,
      value: { minimumVersion: "15.0", enforcement: "warn", deferralDays: 7 },
    });
  });

  it("anchors the deferral window to the providing policy's save time", () => {
    const rule = osPolicyRuleFromConfiguration({
      kind: "mttx.apple.osUpdate.macos",
      data: { minimumVersion: "15.0", enforcement: "enforce", deferralDays: 7 },
      updatedAt: "2026-11-15T12:00:00.000Z",
    });

    expect(rule).toMatchObject({ platform: "macos", enforcement: "enforce", minimumVersion: "15.0" });
    expect(osPolicyDeferralEndsAt(rule!)).toEqual(new Date("2026-11-22T12:00:00.000Z"));
    expect(osUpdateConfigurationFromRule(rule!)).toEqual({
      minimumVersion: "15.0",
      enforcement: "enforce",
      deferralDays: 7,
    });
  });
});
