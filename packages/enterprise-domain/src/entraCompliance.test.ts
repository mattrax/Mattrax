import { describe, expect, it } from "vitest";
import {
  DEFAULT_ENTRA_COMPLIANCE_CONFIG,
  DEFAULT_ENTRA_COMPLIANCE_RULES,
  ENTRA_COMPLIANCE_CAPABILITIES,
  applyEntraComplianceGrace,
  applyEntraComplianceRuleGrace,
  buildEntraComplianceReport,
  deriveEntraCompliance,
  entraComplianceConfigProblem,
  entraComplianceRuleProblem,
  entraComplianceRulesProblem,
  entraComplianceStateChanged,
  entraDeviceMapping,
  mergeEntraComplianceConfig,
} from "./entraCompliance.js";
import type {
  DeviceHealth,
  EntraComplianceConfig,
  EntraComplianceEvidence,
  EntraComplianceRule,
  EntraComplianceRuleId,
  OsComplianceInfo,
  EntraComplianceDeviceInput,
} from "./index.js";

const healthy = (overrides: Partial<DeviceHealth> = {}): DeviceHealth => ({
  level: "healthy",
  reasons: [],
  lastSeenAt: "2026-11-20T00:00:00.000Z",
  stale: false,
  online: true,
  ...overrides,
});

const config = (overrides: Partial<EntraComplianceConfig> = {}): EntraComplianceConfig => ({
  ...DEFAULT_ENTRA_COMPLIANCE_CONFIG,
  enabled: true,
  ...overrides,
});

const os = (overrides: Partial<OsComplianceInfo> = {}): OsComplianceInfo => ({
  status: "compliant",
  reason: "up_to_date",
  platform: "windows",
  currentVersion: "11.0",
  minimumVersion: "10.0",
  targetVersion: "11.0",
  latestVersion: "11.0",
  enforcement: "warn",
  enforced: false,
  updateKnowledge: "unknown",
  deferralEndsAt: null,
  ...overrides,
});

const windows = (overrides: Partial<EntraComplianceDeviceInput> = {}) => ({
  proto: "win",
  status: "enrolled",
  osVersion: "11.0",
  serial: "SERIAL-1",
  entraDeviceId: "aad-device-1",
  ...overrides,
});

describe("Entra compliance mapping", () => {
  it("maps a healthy Windows device to compliant and matches it by AAD device id", () => {
    const result = deriveEntraCompliance({
      device: windows(),
      health: healthy(),
      osCompliance: os(),
      config: config({ platforms: ["windows"] }),
    });

    expect(result.state).toBe("compliant");
    expect(result.platform).toBe("windows");
    expect(result.mapping).toEqual({
      status: "matched",
      method: "entra-device-id",
      entraDeviceId: "aad-device-1",
      serial: "SERIAL-1",
    });
    expect(result.reasons.map((reason) => reason.code)).toContain("health.healthy");
  });

  it("turns a warning health reason into non-compliant with the reason codes attached", () => {
    const result = deriveEntraCompliance({
      device: windows(),
      health: healthy({
        level: "attention",
        reasons: [{ code: "filevault_disabled", label: "FileVault off", severity: "warning" }],
      }),
      osCompliance: os(),
      config: config(),
    });

    expect(result.state).toBe("non-compliant");
    expect(result.reasons.map((reason) => reason.code)).toEqual(
      expect.arrayContaining(["health.attention", "health.filevault_disabled"]),
    );
    expect(
      result.reasons.find((reason) => reason.code === "health.filevault_disabled"),
    ).toMatchObject({
      source: "health",
      severity: "warning",
    });
  });

  it("honours the OS minimum but ignores an unavailable update feed", () => {
    const below = deriveEntraCompliance({
      device: windows(),
      health: healthy(),
      osCompliance: os({ status: "below-minimum", reason: "below_minimum" }),
      config: config(),
    });

    expect(below.state).toBe("non-compliant");
    expect(below.reasons.map((reason) => reason.code)).toContain("os.below_minimum");

    const feedDown = deriveEntraCompliance({
      device: { ...windows(), proto: "apple", osEdition: "macOS" },
      health: healthy(),
      osCompliance: os({
        platform: "macos",
        status: "unknown",
        reason: "feed_unavailable",
        minimumVersion: "14.0",
      }),
      config: config(),
    });

    expect(feedDown.state).toBe("compliant");
  });

  it("does not treat missing evidence as compliant unless the tenant opts in", () => {
    const unknown = deriveEntraCompliance({
      device: windows(),
      health: healthy({ level: "unknown" }),
      osCompliance: os(),
      config: config(),
    });
    expect(unknown.state).toBe("unknown");

    const blocked = deriveEntraCompliance({
      device: windows(),
      health: healthy({ level: "unknown" }),
      osCompliance: os(),
      config: config({ unknownIsNonCompliant: true }),
    });
    expect(blocked.state).toBe("non-compliant");
    expect(blocked.reasons.map((reason) => reason.code)).toContain("capability.unknown_evidence");
  });

  it("revokes compliance for an unenrolled device and skips an enrolling one", () => {
    const unenrolled = deriveEntraCompliance({
      device: windows({ status: "unenrolled" }),
      health: healthy({ level: "critical" }),
      osCompliance: os(),
      config: config(),
    });
    expect(unenrolled.state).toBe("non-compliant");
    expect(unenrolled.reasons.map((reason) => reason.code)).toContain("management.unenrolled");

    const enrolling = deriveEntraCompliance({
      device: windows({ status: "enrolling" }),
      health: healthy({ level: "attention" }),
      osCompliance: os(),
      config: config(),
    });
    expect(enrolling.state).toBe("not-applicable");
    expect(enrolling.reasons.map((reason) => reason.code)).toContain("management.enrolling");
  });

  it("reports a disabled platform as not-applicable instead of compliant", () => {
    const result = deriveEntraCompliance({
      device: windows(),
      health: healthy(),
      osCompliance: os(),
      config: config({ platforms: ["macos"] }),
    });

    expect(result.state).toBe("not-applicable");
    expect(result.reasons.map((reason) => reason.code)).toContain(
      "capability.platform_disabled.windows",
    );
  });
});

describe("Entra device matching", () => {
  it("uses the AAD device id for Windows", () => {
    expect(entraDeviceMapping({ proto: "win", entraDeviceId: "aad-1", serial: "S1" })).toEqual({
      status: "matched",
      method: "entra-device-id",
      entraDeviceId: "aad-1",
      serial: "S1",
    });
  });

  it("treats an Apple serial as a candidate, not a match", () => {
    expect(entraDeviceMapping({ proto: "apple", serial: "S1" })).toEqual({
      status: "candidate",
      method: "serial",
      entraDeviceId: null,
      serial: "S1",
    });
  });

  it("reports no identifier as unmatched", () => {
    expect(entraDeviceMapping({ proto: "apple" })).toEqual({
      status: "unmatched",
      method: "none",
      entraDeviceId: null,
      serial: null,
    });
  });
});

describe("Entra compliance grace", () => {
  const start = new Date("2026-11-20T00:00:00.000Z");

  it("delays the first downgrade and then reports non-compliant", () => {
    const first = applyEntraComplianceGrace({
      state: "non-compliant",
      nonCompliantSince: null,
      now: start,
      gracePeriodMinutes: 60,
    });
    expect(first.state).toBe("compliant");
    expect(first.nonCompliantSince).toEqual(start);

    const inside = applyEntraComplianceGrace({
      state: "non-compliant",
      nonCompliantSince: first.nonCompliantSince,
      now: new Date(start.getTime() + 30 * 60_000),
      gracePeriodMinutes: 60,
    });
    expect(inside.state).toBe("compliant");

    const expired = applyEntraComplianceGrace({
      state: "non-compliant",
      nonCompliantSince: first.nonCompliantSince,
      now: new Date(start.getTime() + 61 * 60_000),
      gracePeriodMinutes: 60,
    });
    expect(expired.state).toBe("non-compliant");
  });

  it("clears the clock when the device recovers and reports immediately at zero grace", () => {
    const recovered = applyEntraComplianceGrace({
      state: "compliant",
      nonCompliantSince: start,
      now: start,
      gracePeriodMinutes: 60,
    });
    expect(recovered).toEqual({ state: "compliant", nonCompliantSince: null });

    const immediate = applyEntraComplianceGrace({
      state: "non-compliant",
      nonCompliantSince: null,
      now: start,
      gracePeriodMinutes: 0,
    });
    expect(immediate.state).toBe("non-compliant");
  });
});

describe("Entra compliance transitions and config", () => {
  it("only treats a state change as a reportable transition", () => {
    expect(entraComplianceStateChanged(null, "compliant")).toBe(true);
    expect(entraComplianceStateChanged("compliant", "compliant")).toBe(false);
    expect(entraComplianceStateChanged("compliant", "non-compliant")).toBe(true);
  });

  it("merges PATCH fields without losing defaults", () => {
    const merged = mergeEntraComplianceConfig(config(), {
      gracePeriodMinutes: 30,
      platforms: ["windows", "windows"],
    });

    expect(merged.platforms).toEqual(["windows"]);
    expect(merged.gracePeriodMinutes).toBe(30);
    expect(merged.includeOsPolicy).toBe(true);
    expect(merged.enabled).toBe(true);
  });

  it("rejects invalid grace and interval values", () => {
    expect(entraComplianceConfigProblem({ gracePeriodMinutes: -1 })).toContain("Grace period");
    expect(entraComplianceConfigProblem({ syncIntervalMinutes: 1.5 })).toContain("Sync interval");
    expect(entraComplianceConfigProblem({ platforms: [] })).toContain("at least one platform");
    expect(entraComplianceConfigProblem({ compliantHealthLevels: [] })).toContain(
      "at least one health level",
    );
    expect(entraComplianceConfigProblem({})).toBeNull();
  });
});

describe("Entra compliance report and capability honesty", () => {
  it("builds the stable export shape with both evaluated and reported state", () => {
    const now = new Date("2026-11-20T00:00:00.000Z");
    const report = buildEntraComplianceReport({
      device: {
        id: "device-1",
        name: "Laptop",
        serial: "SERIAL-1",
        osVersion: "11.0",
        osBuild: "22631",
        model: "Surface",
      },
      platform: "windows",
      mapping: {
        status: "matched",
        method: "entra-device-id",
        entraDeviceId: "aad-1",
        serial: "SERIAL-1",
      },
      evaluatedState: "non-compliant",
      state: "compliant",
      reasons: [
        { code: "health.attention", label: "Attention", source: "health", severity: "error" },
      ],
      now,
    });

    expect(report).toMatchObject({
      schemaVersion: 1,
      generatedAt: now.toISOString(),
      device: { id: "device-1", platform: "windows", managementState: "managed" },
      compliance: {
        state: "compliant",
        evaluatedState: "non-compliant",
        observedAt: now.toISOString(),
      },
    });
  });

  it("advertises direct Graph only for Windows and partner onboarding elsewhere", () => {
    expect(ENTRA_COMPLIANCE_CAPABILITIES.windows).toMatchObject({
      directGraph: true,
      partnerRequired: false,
    });

    for (const platform of ["macos", "ios", "ipados", "android"] as const)
      expect(ENTRA_COMPLIANCE_CAPABILITIES[platform]).toMatchObject({
        directGraph: false,
        partnerRequired: true,
      });
  });
});

const rule = (overrides: Partial<EntraComplianceRule> = {}): EntraComplianceRule => ({
  id: "managed",
  enabled: true,
  graceMinutes: 0,
  ...overrides,
});

const deriveWith = (input: {
  config?: Partial<EntraComplianceConfig>;
  device?: Partial<EntraComplianceDeviceInput>;
  evidence?: EntraComplianceEvidence;
  osCompliance?: OsComplianceInfo | null;
  health?: Partial<DeviceHealth>;
}) =>
  deriveEntraCompliance({
    device: windows(input.device),
    health: healthy(input.health),
    osCompliance: input.osCompliance ?? os(),
    config: config({ rules: [], ...input.config }),
    evidence: input.evidence ?? {},
  });

describe("Entra compliance ordered rules", () => {
  it("reports managed enrollment and rejects BYOD or an unreleased ADE device", () => {
    const rules = [rule({ id: "managed" })];

    expect(deriveWith({ config: { rules } }).state).toBe("compliant");
    expect(
      deriveWith({
        config: { rules },
        device: { proto: "apple", osEdition: "iOS" },
        evidence: { appleEnrollmentMode: "user" },
      }).reasons,
    ).toEqual(
      expect.arrayContaining([
        expect.objectContaining({ code: "rule.managed.failed", severity: "error" }),
      ]),
    );
    expect(
      deriveWith({
        config: { rules },
        device: { proto: "apple", osEdition: "macOS" },
        evidence: { awaitingConfiguration: true },
      }).state,
    ).toBe("non-compliant");
    expect(
      deriveWith({ config: { rules }, evidence: { supervised: false } }).reasons,
    ).toEqual(expect.arrayContaining([expect.objectContaining({ code: "rule.managed.failed" })]));
  });

  it("evaluates encryption only where the platform has FileVault, BitLocker or Android evidence", () => {
    const rules = [rule({ id: "encryption" })];

    expect(deriveWith({ config: { rules }, evidence: { encryption: "enabled" } }).state).toBe(
      "compliant",
    );
    expect(
      deriveWith({ config: { rules }, evidence: { encryption: "disabled" } }).reasons,
    ).toEqual(
      expect.arrayContaining([
        expect.objectContaining({ code: "rule.encryption.failed", severity: "error" }),
      ]),
    );
    expect(
      deriveWith({ config: { rules }, evidence: { encryption: "unknown" } }).state,
    ).toBe("unknown");
    expect(
      deriveWith({
        config: { rules },
        device: { proto: "apple", osEdition: "iOS" },
      }).reasons,
    ).toEqual(
      expect.arrayContaining([
        expect.objectContaining({ code: "rule.encryption.not_applicable" }),
      ]),
    );
  });

  it("requires a passcode on iOS, iPadOS and Android only", () => {
    const rules = [rule({ id: "passcode" })];
    const ios = (evidence: EntraComplianceEvidence) =>
      deriveWith({
        config: { rules },
        device: { proto: "apple", osEdition: "iOS" },
        evidence,
      });

    expect(ios({ passcodeSet: true }).state).toBe("compliant");
    expect(ios({ passcodeSet: false }).reasons).toEqual(
      expect.arrayContaining([expect.objectContaining({ code: "rule.passcode.failed" })]),
    );
    expect(ios({ passcodeSet: null }).state).toBe("unknown");
    expect(
      deriveWith({
        config: { rules },
        device: { proto: "apple", osEdition: "macOS" },
      }).reasons,
    ).toEqual(
      expect.arrayContaining([expect.objectContaining({ code: "rule.passcode.not_applicable" })]),
    );
  });

  it("requires the platform firewall on macOS and Windows", () => {
    const rules = [rule({ id: "firewall" })];
    const macos = (evidence: EntraComplianceEvidence) =>
      deriveWith({
        config: { rules },
        device: { proto: "apple", osEdition: "macOS" },
        evidence,
      });

    expect(macos({ firewallEnabled: true }).state).toBe("compliant");
    expect(macos({ firewallEnabled: false }).reasons).toEqual(
      expect.arrayContaining([expect.objectContaining({ code: "rule.firewall.failed" })]),
    );
    expect(macos({}).state).toBe("unknown");
    expect(
      deriveWith({
        config: { rules },
        device: { proto: "android" },
      }).reasons,
    ).toEqual(
      expect.arrayContaining([expect.objectContaining({ code: "rule.firewall.not_applicable" })]),
    );
  });

  it("separates jailbreak (Apple) from root (Android)", () => {
    const jailbreak = [rule({ id: "jailbreak" })];
    const root = [rule({ id: "root" })];

    expect(
      deriveWith({
        config: { rules: jailbreak },
        device: { proto: "apple", osEdition: "iOS" },
        evidence: { compromised: false },
      }).state,
    ).toBe("compliant");
    expect(
      deriveWith({
        config: { rules: jailbreak },
        device: { proto: "apple", osEdition: "iOS" },
        evidence: { compromised: true },
      }).reasons,
    ).toEqual(
      expect.arrayContaining([expect.objectContaining({ code: "rule.jailbreak.failed" })]),
    );
    expect(
      deriveWith({
        config: { rules: root },
        device: { proto: "android" },
        evidence: { compromised: true },
      }).reasons,
    ).toEqual(expect.arrayContaining([expect.objectContaining({ code: "rule.root.failed" })]));
    expect(
      deriveWith({
        config: { rules: jailbreak },
        device: { proto: "android" },
      }).reasons,
    ).toEqual(
      expect.arrayContaining([expect.objectContaining({ code: "rule.jailbreak.not_applicable" })]),
    );
  });

  it("fails a stale check-in and an empty disk, and treats missing numbers as unknown", () => {
    const stale = [rule({ id: "staleCheckIn", threshold: 7 })];
    const disk = [rule({ id: "diskSpace", threshold: 10 })];

    expect(deriveWith({ config: { rules: stale }, evidence: { daysSinceCheckIn: 3 } }).state).toBe(
      "compliant",
    );
    expect(
      deriveWith({ config: { rules: stale }, evidence: { daysSinceCheckIn: 8 } }).reasons,
    ).toEqual(
      expect.arrayContaining([
        expect.objectContaining({ code: "rule.stale_check_in.failed" }),
      ]),
    );
    expect(deriveWith({ config: { rules: stale }, evidence: {} }).state).toBe("unknown");
    expect(deriveWith({ config: { rules: disk }, evidence: { freeDiskGb: 50 } }).state).toBe(
      "compliant",
    );
    expect(
      deriveWith({ config: { rules: disk }, evidence: { freeDiskGb: 1 } }).reasons,
    ).toEqual(
      expect.arrayContaining([expect.objectContaining({ code: "rule.disk_space.failed" })]),
    );
    expect(deriveWith({ config: { rules: disk }, evidence: {} }).state).toBe("unknown");
  });

  it("requires an installed app and an applied configuration kind", () => {
    const app = [rule({ id: "requiredApp", target: "com.example.app" })];
    const profile = [rule({ id: "requiredProfile", target: "mttx.apple.settings" })];

    expect(
      deriveWith({
        config: { rules: app },
        evidence: { installedAppIds: ["com.example.app"], appInventoryReported: true },
      }).state,
    ).toBe("compliant");
    expect(
      deriveWith({
        config: { rules: app },
        evidence: { installedAppIds: ["com.other.app"], appInventoryReported: true },
      }).reasons,
    ).toEqual(
      expect.arrayContaining([expect.objectContaining({ code: "rule.required_app.failed" })]),
    );
    expect(
      deriveWith({
        config: { rules: app },
        evidence: { installedAppIds: [], appInventoryReported: false },
      }).state,
    ).toBe("unknown");
    expect(
      deriveWith({
        config: { rules: profile },
        evidence: { profileKinds: ["mttx.apple.settings"] },
      }).state,
    ).toBe("compliant");
    expect(
      deriveWith({ config: { rules: profile }, evidence: { profileKinds: [] } }).reasons,
    ).toEqual(
      expect.arrayContaining([
        expect.objectContaining({ code: "rule.required_profile.failed" }),
      ]),
    );
    expect(deriveWith({ config: { rules: profile }, evidence: {} }).state).toBe("unknown");
  });

  it("reuses the OS-policy evidence and keeps a feed outage non-blocking", () => {
    const rules = [rule({ id: "osMinimum" })];

    expect(
      deriveWith({
        config: { rules },
        osCompliance: os({ status: "below-minimum", reason: "below_minimum" }),
      }).reasons,
    ).toEqual(expect.arrayContaining([expect.objectContaining({ code: "os.below_minimum" })]));
    expect(
      deriveWith({
        config: { rules },
        osCompliance: os({
          status: "unknown",
          reason: "version_not_in_feed",
          minimumVersion: "14.0",
          platform: "macos",
        }),
        device: { proto: "apple", osEdition: "macOS" },
      }).state,
    ).toBe("unknown");
    expect(
      deriveWith({
        config: { rules },
        osCompliance: os({
          status: "unknown",
          reason: "feed_unavailable",
          minimumVersion: "14.0",
          platform: "macos",
        }),
        device: { proto: "apple", osEdition: "macOS" },
      }).state,
    ).toBe("compliant");
    expect(
      deriveWith({
        config: { rules },
        osCompliance: os({
          minimumVersion: null,
          status: "unknown",
          reason: "platform_not_covered",
        }),
      }).reasons,
    ).toEqual(
      expect.arrayContaining([expect.objectContaining({ code: "rule.os_minimum.not_applicable" })]),
    );
  });

  it("emits rule reasons in the configured order", () => {
    const result = deriveWith({
      config: {
        rules: [
          rule({ id: "diskSpace", threshold: 100 }),
          rule({ id: "managed" }),
          rule({ id: "encryption" }),
        ],
      },
      evidence: { freeDiskGb: 1, encryption: "disabled" },
    });

    expect(result.reasons.map((reason) => reason.code)).toEqual(
      expect.arrayContaining([
        "rule.disk_space.failed",
        "rule.managed.ok",
        "rule.encryption.failed",
      ]),
    );

    const codes = result.reasons.map((reason) => reason.code);
    const disk = codes.indexOf("rule.disk_space.failed");
    const managed = codes.indexOf("rule.managed.ok");
    const encryption = codes.indexOf("rule.encryption.failed");

    expect(disk).toBeLessThan(managed);
    expect(managed).toBeLessThan(encryption);
  });

  it("applies grace per rule and persists an independent clock", () => {
    const start = new Date("2026-11-20T00:00:00.000Z");
    const result = deriveEntraCompliance({
      device: windows(),
      health: healthy(),
      config: config({
        rules: [
          rule({ id: "diskSpace", threshold: 10, graceMinutes: 60 }),
          rule({ id: "encryption", graceMinutes: 0 }),
        ],
      }),
      evidence: { freeDiskGb: 1, encryption: "disabled" },
    });
    const first = applyEntraComplianceRuleGrace({
      result,
      config: config({
        rules: [
          rule({ id: "diskSpace", threshold: 10, graceMinutes: 60 }),
          rule({ id: "encryption", graceMinutes: 0 }),
        ],
      }),
      nonCompliantSince: null,
      ruleNonCompliantSince: null,
      now: start,
    });

    expect(first.state).toBe("non-compliant");
    expect(first.reasons.find((item) => item.code === "rule.disk_space.failed")).toMatchObject({
      severity: "warning",
      graceUntil: new Date(start.getTime() + 60 * 60_000).toISOString(),
    });
    expect(first.ruleNonCompliantSince.diskSpace).toBe(start.toISOString());
    expect(first.ruleNonCompliantSince.encryption).toBe(start.toISOString());

    const onlyDisk = deriveEntraCompliance({
      device: windows(),
      health: healthy(),
      config: config({ rules: [rule({ id: "diskSpace", threshold: 10, graceMinutes: 60 })] }),
      evidence: { freeDiskGb: 1 },
    });
    const inside = applyEntraComplianceRuleGrace({
      result: onlyDisk,
      config: config({ rules: [rule({ id: "diskSpace", threshold: 10, graceMinutes: 60 })] }),
      nonCompliantSince: null,
      ruleNonCompliantSince: { diskSpace: start.toISOString() },
      now: new Date(start.getTime() + 30 * 60_000),
    });

    expect(inside.state).toBe("compliant");

    const expired = applyEntraComplianceRuleGrace({
      result: onlyDisk,
      config: config({ rules: [rule({ id: "diskSpace", threshold: 10, graceMinutes: 60 })] }),
      nonCompliantSince: null,
      ruleNonCompliantSince: { diskSpace: start.toISOString() },
      now: new Date(start.getTime() + 61 * 60_000),
    });

    expect(expired.state).toBe("non-compliant");

    const recovered = applyEntraComplianceRuleGrace({
      result: deriveWith({ config: { rules: [] } }),
      config: config({ rules: [] }),
      nonCompliantSince: null,
      ruleNonCompliantSince: { diskSpace: start.toISOString() },
      now: start,
    });

    expect(recovered.ruleNonCompliantSince).toEqual({});
  });

  it("treats missing evidence as unknown unless the tenant opts into blocking", () => {
    const rules = [rule({ id: "firewall" })];
    const unknown = deriveWith({ config: { rules } });

    expect(unknown.state).toBe("unknown");
    expect(unknown.reasons).toEqual(
      expect.arrayContaining([
        expect.objectContaining({ code: "rule.firewall.unknown", severity: "warning" }),
      ]),
    );

    const blocked = deriveWith({ config: { rules, unknownIsNonCompliant: true } });
    expect(blocked.state).toBe("non-compliant");
    expect(blocked.reasons).toEqual(
      expect.arrayContaining([
        expect.objectContaining({ code: "capability.unknown_evidence", severity: "error" }),
      ]),
    );

    const graced = applyEntraComplianceRuleGrace({
      result: deriveWith({
        config: { rules: [rule({ id: "firewall", graceMinutes: 60 })], unknownIsNonCompliant: true },
      }),
      config: config({
        rules: [rule({ id: "firewall", graceMinutes: 60 })],
        unknownIsNonCompliant: true,
      }),
      nonCompliantSince: null,
      ruleNonCompliantSince: null,
      now: new Date("2026-11-20T00:00:00.000Z"),
    });

    expect(graced.state).toBe("unknown");
  });
});

describe("Entra compliance rule validation and migration", () => {
  it("rejects unknown ids, duplicates, out-of-range values and missing targets", () => {
    expect(
      entraComplianceRuleProblem(rule({ id: "not-a-rule" as EntraComplianceRuleId })),
    ).toContain("not a recognised");
    expect(
      entraComplianceRulesProblem([rule({ id: "managed" }), rule({ id: "managed" })]),
    ).toContain("more than once");
    expect(entraComplianceRuleProblem(rule({ graceMinutes: -1 }))).toContain("grace");
    expect(entraComplianceRuleProblem(rule({ graceMinutes: 1.5 }))).toContain("grace");
    expect(
      entraComplianceRuleProblem(rule({ id: "staleCheckIn", threshold: 0 })),
    ).toContain("days");
    expect(
      entraComplianceRuleProblem(rule({ id: "staleCheckIn", threshold: 400 })),
    ).toContain("days");
    expect(entraComplianceRuleProblem(rule({ id: "diskSpace", threshold: 0 }))).toContain("GB");
    expect(entraComplianceRuleProblem(rule({ id: "requiredApp" }))).toContain("bundle");
    expect(
      entraComplianceRuleProblem(rule({ id: "requiredProfile", target: "   " })),
    ).toContain("configuration kind");
    expect(
      entraComplianceRuleProblem(rule({ id: "requiredApp", target: "x".repeat(256) })),
    ).toContain("255");
    expect(entraComplianceRuleProblem(rule({ threshold: 5 }))).toContain("does not use");
    expect(entraComplianceRuleProblem(rule({ target: "x" }))).toContain("does not use");
    expect(entraComplianceRulesProblem([rule(), rule({ id: "osMinimum" })])).toBeNull();
    expect(entraComplianceConfigProblem({ rules: [rule({ id: "managed" })] })).toBeNull();
    expect(
      entraComplianceConfigProblem({
        rules: [rule({ id: "managed" }), rule({ id: "managed" })],
      }),
    ).toContain("more than once");
    expect(() =>
      mergeEntraComplianceConfig(config(), {
        rules: [rule({ id: "managed" }), rule({ id: "managed" })],
      }),
    ).toThrow(/more than once/);
  });

  it("migrates the OS toggle into the rule list and keeps the legacy default", () => {
    expect(DEFAULT_ENTRA_COMPLIANCE_CONFIG.rules).toEqual(DEFAULT_ENTRA_COMPLIANCE_RULES);
    expect(DEFAULT_ENTRA_COMPLIANCE_RULES.map((entry) => entry.id)).toEqual(["osMinimum"]);

    const disabled = mergeEntraComplianceConfig(config(), { includeOsPolicy: false });
    expect(disabled.includeOsPolicy).toBe(false);
    expect(disabled.rules.find((entry) => entry.id === "osMinimum")?.enabled).toBe(false);

    const enabled = mergeEntraComplianceConfig(disabled, { includeOsPolicy: true });
    expect(enabled.rules.find((entry) => entry.id === "osMinimum")?.enabled).toBe(true);

    const replaced = mergeEntraComplianceConfig(config(), {
      rules: [rule({ id: "managed" }), rule({ id: "osMinimum", enabled: false })],
    });
    expect(replaced.includeOsPolicy).toBe(false);

    const completed = mergeEntraComplianceConfig(config(), {
      rules: [rule({ id: "staleCheckIn" })],
    });
    expect(completed.rules[0]?.threshold).toBe(7);
  });

  it("labels a tenant-accepted health level without claiming it is healthy", () => {
    const result = deriveWith({
      config: { compliantHealthLevels: ["attention"], rules: [] },
      health: { level: "attention", reasons: [] },
    });

    expect(result.state).toBe("compliant");
    expect(result.reasons.find((reason) => reason.code === "health.healthy")?.label).toBe(
      "Device health is attention, which this tenant treats as compliant.",
    );
  });
});
