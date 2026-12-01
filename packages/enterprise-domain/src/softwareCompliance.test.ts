import { describe, expect, it } from "vitest";
import {
  applicationUsageDay,
  applicationUsageRetentionCutoff,
  buildSoftwareComplianceReport,
  licensedSoftwareProblem,
  normaliseApplicationUsageReport,
  softwareComplianceCsv,
} from "./index.js";

const now = new Date("2026-12-01T12:00:00.000Z");

const licence = (input: Partial<Parameters<typeof buildSoftwareComplianceReport>[0]["licences"][number]>) => ({
  id: "licence-1",
  name: "Example App",
  vendor: "Example Inc.",
  platform: "apple" as const,
  identifier: "com.example.app",
  licenseMetric: "per-device" as const,
  seatsOwned: 10,
  renewalAt: null,
  annualCostCents: null,
  currency: "USD",
  notes: null,
  createdAt: now.toISOString(),
  updatedAt: now.toISOString(),
  createdAtDate: now,
  updatedAtDate: now,
  ...input,
});

const report = (input: Partial<Parameters<typeof buildSoftwareComplianceReport>[0]> = {}) =>
  buildSoftwareComplianceReport({
    now,
    usageEnabled: true,
    retentionDays: 365,
    devicesReportingUsage: 0,
    lastReportedDay: null,
    installed: [],
    usage30: [],
    usage90: [],
    licences: [],
    ...input,
  });

describe("application usage ingestion", () => {
  it("accepts a real UTC day and rejects malformed or stale ones", () => {
    expect(applicationUsageDay("2026-12-01", now)).toEqual({ day: "2026-12-01" });
    expect(applicationUsageDay("2026-02-30", now)).toHaveProperty("problem");
    expect(applicationUsageDay("12/01/2026", now)).toHaveProperty("problem");
    expect(applicationUsageDay("2026-01-01", now)).toHaveProperty("problem");
    expect(applicationUsageDay("2026-12-05", now)).toHaveProperty("problem");
  });

  it("trims, lowercases ids, bounds names and caps a day of usage", () => {
    const longName = "x".repeat(400);
    const normalised = normaliseApplicationUsageReport(
      {
        day: "2026-12-01",
        apps: [
          { applicationId: " com.example.APP ", name: "Example", activeSeconds: 100 },
          { applicationId: "com.example.app", activeSeconds: 50 },
          { applicationId: "com.example.other", name: longName, activeSeconds: 999_999 },
        ],
      },
      now,
    );

    expect(normalised).toMatchObject({
      report: {
        day: "2026-12-01",
        rows: [
          { applicationId: "com.example.app", name: "Example", activeSeconds: 150 },
          { applicationId: "com.example.other", name: longName.slice(0, 255), activeSeconds: 86_400 },
        ],
      },
    });
  });

  it("rejects negative time and an empty id", () => {
    expect(
      normaliseApplicationUsageReport(
        { day: "2026-12-01", apps: [{ applicationId: "com.example.app", activeSeconds: -1 }] },
        now,
      ),
    ).toHaveProperty("problem");
    expect(
      normaliseApplicationUsageReport(
        { day: "2026-12-01", apps: [{ applicationId: " ", activeSeconds: 1 }] },
        now,
      ),
    ).toHaveProperty("problem");
  });

  it("computes a retention cutoff and disables it with zero", () => {
    expect(applicationUsageRetentionCutoff(now, 365)).toBe("2025-12-01");
    expect(applicationUsageRetentionCutoff(now, 0)).toBeNull();
  });
});

describe("licence compliance", () => {
  it("flags over-allocation from installed devices, not usage", () => {
    const result = report({
      installed: [
        {
          applicationId: "com.example.app",
          name: "Example App",
          platform: "apple",
          appleFamily: "macos",
          deviceCount: 12,
          lastReportedAt: now,
        },
      ],
      licences: [licence({ seatsOwned: 10 })],
    });

    expect(result.licences[0]).toMatchObject({
      installedDevices: 12,
      seatsOwned: 10,
      overBy: 2,
      seatsAvailable: 0,
      status: "over-allocated",
    });
    expect(result.totals.overAllocated).toBe(1);
  });

  it("flags an unused macOS title only when the platform reports usage", () => {
    const mac = report({
      devicesReportingUsage: 1,
      installed: [
        {
          applicationId: "com.example.app",
          name: "Example App",
          platform: "apple",
          appleFamily: "macos",
          deviceCount: 3,
          lastReportedAt: now,
        },
      ],
      licences: [licence({ seatsOwned: 10 })],
    });

    expect(mac.licences[0]?.status).toBe("unused");

    const windows = report({
      installed: [
        {
          applicationId: "{PRODUCT-CODE}",
          name: "Example App",
          platform: "win",
          appleFamily: null,
          deviceCount: 3,
          lastReportedAt: now,
        },
      ],
      licences: [
        licence({
          platform: "win",
          identifier: "{PRODUCT-CODE}",
          seatsOwned: 10,
        }),
      ],
    });

    // Windows has no usage sampler, so "no usage rows" cannot mean unused.
    expect(windows.licences[0]?.status).toBe("unknown");
    expect(windows.licences[0]?.usedLast90Days).toBe(0);

    const noReportsYet = report({
      installed: [
        {
          applicationId: "com.example.app",
          name: "Example App",
          platform: "apple",
          appleFamily: "macos",
          deviceCount: 3,
          lastReportedAt: now,
        },
      ],
      licences: [licence({ seatsOwned: 10 })],
    });

    // A supported platform with no reporting device is also unknown: Mattrax
    // has not observed "no use", only "no telemetry".
    expect(noReportsYet.licences[0]?.status).toBe("unknown");
  });

  it("does not call an iPad-only title unused because a Mac reports usage", () => {
    const result = report({
      devicesReportingUsage: 1,
      installed: [
        {
          applicationId: "com.example.ipad",
          name: "iPad App",
          platform: "apple",
          appleFamily: "ipados",
          deviceCount: 4,
          lastReportedAt: now,
        },
      ],
      licences: [licence({ identifier: "com.example.ipad", seatsOwned: 10 })],
    });

    expect(result.licences[0]).toMatchObject({
      installedDevices: 4,
      status: "unknown",
      usedLast90Days: 0,
    });
    expect(result.applications[0]).toMatchObject({ usageReported: false });
  });

  it("compares usage windows and matches by name when no identifier is set", () => {
    const result = report({
      devicesReportingUsage: 1,
      installed: [
        {
          applicationId: "com.example.app",
          name: "Example App",
          platform: "apple",
          appleFamily: "macos",
          deviceCount: 4,
          lastReportedAt: now,
        },
      ],
      usage30: [
        { applicationId: "com.example.app", name: "Example App", platform: "apple", deviceCount: 2, lastDay: "2026-11-28" },
      ],
      usage90: [
        { applicationId: "com.example.app", name: "Example App", platform: "apple", deviceCount: 3, lastDay: "2026-11-28" },
      ],
      licences: [licence({ identifier: null, seatsOwned: 5 })],
    });

    expect(result.licences[0]).toMatchObject({
      installedDevices: 4,
      usedLast30Days: 2,
      usedLast90Days: 3,
      status: "compliant",
      lastUsedAt: "2026-11-28",
    });
  });

  it("marks per-user and per-seat metrics as device-based and reports renewals", () => {
    const result = report({
      devicesReportingUsage: 1,
      installed: [
        {
          applicationId: "com.example.app",
          name: "Example App",
          platform: "apple",
          appleFamily: "macos",
          deviceCount: 1,
          lastReportedAt: now,
        },
      ],
      usage90: [
        { applicationId: "com.example.app", name: "Example App", platform: "apple", deviceCount: 1, lastDay: "2026-11-30" },
      ],
      licences: [
        licence({
          licenseMetric: "per-user",
          seatsOwned: 5,
          renewalAt: "2026-12-15T00:00:00.000Z",
          annualCostCents: 12_500,
        }),
      ],
    });

    expect(result.licences[0]).toMatchObject({
      countBasis: "device",
      renewalDue: true,
      status: "compliant",
      annualCostCents: 12_500,
    });
    expect(result.totals.renewalsDue).toBe(1);
  });

  it("does not present unmeasured usage as zero", () => {
    const result = report({
      installed: [
        {
          applicationId: "com.example.app",
          name: "Example App",
          platform: "apple",
          appleFamily: "macos",
          deviceCount: 2,
          lastReportedAt: now,
        },
      ],
      licences: [licence({ seatsOwned: 5 })],
    });

    expect(result.applications[0]?.usageReported).toBe(false);
    expect(result.licences[0]?.usageReported).toBe(false);

    const [header, row] = softwareComplianceCsv(result).split("\n");
    const columns = header!.split(",");
    const cells = row!.split(",");

    expect(cells[columns.indexOf("used_30_days")]).toBe("");
    expect(cells[columns.indexOf("used_90_days")]).toBe("");
    expect(cells[columns.indexOf("last_used_at")]).toBe("");
  });

  it("includes usage-only and unlicensed applications without inventing a platform", () => {
    const result = report({
      usage90: [
        { applicationId: "com.example.used", name: "Used Only", platform: "apple", deviceCount: 2, lastDay: "2026-11-30" },
      ],
    });

    expect(result.applications).toEqual([
      expect.objectContaining({
        applicationId: "com.example.used",
        platform: "apple",
        installedDevices: 0,
        usedLast90Days: 2,
        licence: null,
      }),
    ]);
  });

  it("validates licence metadata", () => {
    const base = {
      name: "Example",
      platform: "apple" as const,
      licenseMetric: "per-device" as const,
      seatsOwned: 5,
      identifier: "com.example.app",
      renewalAt: null,
      annualCostCents: null,
      currency: null,
      notes: null,
      vendor: null,
    };

    expect(licensedSoftwareProblem(base)).toBeUndefined();
    expect(licensedSoftwareProblem({ ...base, name: " " })).toBeTruthy();
    expect(licensedSoftwareProblem({ ...base, seatsOwned: -1 })).toBeTruthy();
    expect(licensedSoftwareProblem({ ...base, currency: "US" })).toBeTruthy();
    expect(licensedSoftwareProblem({ ...base, renewalAt: "not-a-date" })).toBeTruthy();
  });

  it("escapes commas and quotes in the CSV export", () => {
    const result = report({
      installed: [
        {
          applicationId: "com.example.app",
          name: "Example App",
          platform: "apple",
          appleFamily: "macos",
          deviceCount: 1,
          lastReportedAt: now,
        },
      ],
      licences: [licence({ name: 'Example, "Pro"', notes: "line\nbreak" })],
    });

    const csv = softwareComplianceCsv(result);

    expect(csv).toContain('"Example, ""Pro"""');
    expect(csv).toContain('"line\nbreak"');
    expect(csv.split("\n").length).toBeGreaterThan(1);
  });
});
