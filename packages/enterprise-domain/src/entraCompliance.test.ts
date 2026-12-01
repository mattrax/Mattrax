import { describe, expect, it } from "vitest";
import {
  DEFAULT_ENTRA_COMPLIANCE_CONFIG,
  ENTRA_COMPLIANCE_CAPABILITIES,
  applyEntraComplianceGrace,
  buildEntraComplianceReport,
  deriveEntraCompliance,
  entraComplianceConfigProblem,
  entraComplianceStateChanged,
  entraDeviceMapping,
  mergeEntraComplianceConfig,
} from "./entraCompliance.js";
import type {
  DeviceHealth,
  EntraComplianceConfig,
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
