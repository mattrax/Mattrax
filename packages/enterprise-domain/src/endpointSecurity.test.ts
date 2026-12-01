import { describe, expect, it } from "vitest";
import {
  SECURITY_LIMITS,
  deriveSecurityPosture,
  securityAgentIsProtecting,
  securityAgentStatusProblem,
  securityEventDedupeKey,
  securityPlatformCapability,
  securityPollUrlProblem,
  securityProviderIsStale,
  securityReportEventProblem,
  securityReportProblem,
  securitySettingsProblem,
} from "./endpointSecurity.ts";
import type { SecurityReportEvent } from "./endpointSecurity.ts";

const now = new Date("2026-12-01T12:00:00.000Z");

const event = (overrides: Partial<SecurityReportEvent> = {}): SecurityReportEvent => ({
  threatName: "OSX.Evil",
  path: "/Applications/Evil.app",
  action: "quarantined",
  severity: "critical",
  occurredAt: "2026-12-01T11:59:00.000Z",
  ...overrides,
});

describe("endpoint security validation", () => {
  it("rejects an empty threat name and oversized fields", () => {
    expect(securityReportEventProblem(event({ threatName: "   " }), now)).toMatch(/threatName/);
    expect(
      securityReportEventProblem(
        event({ threatName: "x".repeat(SECURITY_LIMITS.maxThreatNameLength + 1) }),
        now,
      ),
    ).toMatch(/threatName/);
    expect(
      securityReportEventProblem(
        event({ path: "x".repeat(SECURITY_LIMITS.maxPathLength + 1) }),
        now,
      ),
    ).toMatch(/path/);
  });

  it("rejects a far-future detection so it cannot escape the alert sweep", () => {
    expect(
      securityReportEventProblem(event({ occurredAt: "2026-12-03T12:00:00.000Z" }), now),
    ).toMatch(/future/);
    expect(
      securityReportEventProblem(event({ occurredAt: "2026-11-30T12:00:00.000Z" }), now),
    ).toBeNull();
  });

  it("caps a report batch", () => {
    const events = Array.from({ length: SECURITY_LIMITS.maxEventsPerReport + 1 }, () => event());

    expect(securityReportProblem({ events }, now)).toMatch(/at most/);
  });

  it("rejects impossible agent state", () => {
    expect(
      securityAgentStatusProblem({ product: "Jamf Protect", installed: false, running: true }, now),
    ).toMatch(/running/);
    expect(
      securityAgentStatusProblem(
        { product: "Jamf Protect", installed: true, running: true, checkedInAt: "not a date" },
        now,
      ),
    ).toMatch(/checkedInAt/);
    expect(
      securityAgentStatusProblem({ product: "Jamf Protect", installed: true, running: true }, now),
    ).toBeNull();
  });

  it("validates retention and recipient settings", () => {
    expect(securitySettingsProblem({ retentionDays: 1 })).toMatch(/between/);
    expect(securitySettingsProblem({ retentionDays: 400 })).toMatch(/between/);
    expect(securitySettingsProblem({ retentionDays: 90 })).toBeNull();
    expect(securitySettingsProblem({ notificationEmails: ["not-an-email"] })).toMatch(/email/);
    expect(securitySettingsProblem({ notificationEmails: ["security@example.com"] })).toBeNull();
  });

  it("accepts only https polling URLs", () => {
    expect(securityPollUrlProblem("http://example.com/poll")).toMatch(/https/);
    expect(securityPollUrlProblem("https://user:pass@example.com/poll")).toMatch(/credentials/);
    expect(securityPollUrlProblem("https://example.com/poll")).toBeNull();
  });
});

describe("endpoint security dedupe", () => {
  it("uses the provider external id when present", () => {
    expect(
      securityEventDedupeKey({
        providerKind: "jamf-protect",
        deviceId: "device-1",
        event: event({ externalId: "det-1" }),
      }),
    ).toBe("jamf-protect:det-1");
  });

  it("derives the same key for the same detection and separates changed evidence", () => {
    const base = securityEventDedupeKey({
      providerKind: "mattrax-agent",
      deviceId: "device-1",
      event: event(),
    });

    expect(
      securityEventDedupeKey({
        providerKind: "mattrax-agent",
        deviceId: "device-1",
        event: event(),
      }),
    ).toBe(base);
    expect(
      securityEventDedupeKey({
        providerKind: "mattrax-agent",
        deviceId: "device-1",
        event: event({ threatName: "OSX.Other" }),
      }),
    ).not.toBe(base);
    expect(
      securityEventDedupeKey({
        providerKind: "sentinelone",
        deviceId: "device-1",
        event: event(),
      }),
    ).not.toBe(base);
  });
});

describe("endpoint security posture", () => {
  const fresh = { lastCheckInAt: "2026-12-01T11:55:00.000Z" };

  it("treats a fresh installed and running agent as protected", () => {
    expect(
      deriveSecurityPosture({
        required: true,
        now,
        agent: {
          product: "Jamf Protect",
          version: "2.1",
          installed: true,
          running: true,
          source: "mattrax-agent",
          lastDetectionAt: null,
          lastDetectionSeverity: null,
          ...fresh,
        },
      }).posture,
    ).toBe("protected");
  });

  it("distinguishes missing, stopped and stale evidence", () => {
    const base = {
      product: "Jamf Protect",
      version: null,
      source: "mattrax-agent" as const,
      lastDetectionAt: null,
      lastDetectionSeverity: null,
      ...fresh,
    };

    expect(
      deriveSecurityPosture({
        required: true,
        now,
        agent: { ...base, installed: false, running: false },
      }).posture,
    ).toBe("missing");
    expect(
      deriveSecurityPosture({
        required: true,
        now,
        agent: { ...base, installed: true, running: false },
      }).posture,
    ).toBe("stopped");
    expect(
      deriveSecurityPosture({
        required: true,
        now,
        agent: {
          ...base,
          installed: true,
          running: true,
          lastCheckInAt: "2026-11-01T12:00:00.000Z",
        },
      }).posture,
    ).toBe("not_reporting");
    expect(deriveSecurityPosture({ required: true, now, agent: null }).posture).toBe(
      "not_reporting",
    );
  });

  it("lets a recent critical detection outrank a stopped agent", () => {
    expect(
      deriveSecurityPosture({
        required: true,
        now,
        agent: {
          product: "Jamf Protect",
          version: null,
          installed: true,
          running: false,
          source: "mattrax-agent",
          lastDetectionAt: "2026-11-30T12:00:00.000Z",
          lastDetectionSeverity: "critical",
          ...fresh,
        },
      }).posture,
    ).toBe("threat");
  });

  it("only counts fresh evidence as protecting", () => {
    expect(
      securityAgentIsProtecting(
        {
          installed: true,
          running: true,
          lastCheckInAt: "2026-11-01T12:00:00.000Z",
        },
        now,
      ),
    ).toBe(false);
  });

  it("treats a provider without a report in the window as stale", () => {
    expect(securityProviderIsStale(null, now)).toBe(true);
    expect(securityProviderIsStale("2026-11-20T12:00:00.000Z", now)).toBe(true);
    expect(securityProviderIsStale("2026-12-01T11:00:00.000Z", now)).toBe(false);
  });
});

describe("platform capabilities", () => {
  it("does not claim Android Play Protect coverage", () => {
    const capability = securityPlatformCapability("android");

    expect(capability.mode).toBe("unavailable");
    expect(capability.detail).toMatch(/does not expose/);
  });

  it("is honest about Windows Defender requiring a report", () => {
    expect(securityPlatformCapability("win").detail).toMatch(/only when/);
  });
});
