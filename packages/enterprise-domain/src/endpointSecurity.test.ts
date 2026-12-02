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
import {
  ENDPOINT_CATALOGUE_PRODUCTS,
  endpointSignatureStatus,
  looksLikeEndpointSecurityProduct,
  matchEndpointCatalogueProduct,
  resolveReportedEndpointProduct,
} from "./endpointCatalogue.ts";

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
    ).toBe("jamf-protect::device-1:det-1");
  });

  it("scopes the external id by device and provider", () => {
    const base = {
      providerKind: "jamf-protect" as const,
      providerId: "provider-1",
      deviceId: "device-1",
      event: event({ externalId: "det-1" }),
    };

    expect(securityEventDedupeKey(base)).toBe("jamf-protect:provider-1:device-1:det-1");
    expect(securityEventDedupeKey({ ...base, deviceId: "device-2" })).not.toBe(
      securityEventDedupeKey(base),
    );
    expect(securityEventDedupeKey({ ...base, providerId: "provider-2" })).not.toBe(
      securityEventDedupeKey(base),
    );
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

  it("requires a verified catalogue signature for protected", () => {
    const agent = {
      product: "Jamf Protect",
      version: "2.1",
      installed: true,
      running: true,
      source: "mattrax-agent" as const,
      known: true,
      lastDetectionAt: null,
      lastDetectionSeverity: null,
      ...fresh,
    };

    expect(
      deriveSecurityPosture({
        required: true,
        now,
        agent: { ...agent, signature: "verified" },
      }).posture,
    ).toBe("protected");
    // A running product whose signature is not verified is not protected.
    expect(
      deriveSecurityPosture({
        required: true,
        now,
        agent: { ...agent, signature: "unknown" },
      }).posture,
    ).toBe("unverified");
    expect(
      deriveSecurityPosture({ required: true, now, agent: { ...agent, signature: undefined } })
        .posture,
    ).toBe("unverified");
  });

  it("distinguishes missing, stopped and stale evidence", () => {
    const base = {
      product: "Jamf Protect",
      version: null,
      source: "mattrax-agent" as const,
      known: true,
      signature: "verified" as const,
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

  it("only counts fresh, verified evidence as protecting", () => {
    const fresh = { lastCheckInAt: "2026-12-01T11:55:00.000Z" };

    expect(
      securityAgentIsProtecting(
        { installed: true, running: true, lastCheckInAt: "2026-11-01T12:00:00.000Z" },
        now,
      ),
    ).toBe(false);
    // A fresh, running product without a verified signature is not protecting.
    expect(
      securityAgentIsProtecting(
        { installed: true, running: true, known: true, signature: "unknown", ...fresh },
        now,
      ),
    ).toBe(false);
    expect(
      securityAgentIsProtecting(
        { installed: true, running: true, known: true, signature: "verified", ...fresh },
        now,
      ),
    ).toBe(true);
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

describe("endpoint catalogue", () => {
  it("matches by bundle id, executable path and launchd label", () => {
    expect(matchEndpointCatalogueProduct({ bundleId: "com.microsoft.wdav" })?.id).toBe(
      "microsoft-defender",
    );
    expect(
      matchEndpointCatalogueProduct({
        executable: "/Library/Application Support/Microsoft/Defender/wdavdaemon",
      })?.id,
    ).toBe("microsoft-defender");
    expect(
      matchEndpointCatalogueProduct({ launchdLabel: "com.crowdstrike.falcon.Agent" })?.id,
    ).toBe("crowdstrike-falcon");
    expect(matchEndpointCatalogueProduct({ bundleId: "com.example.notes" })).toBeNull();
  });

  it("covers every product the issue names", () => {
    const ids = ENDPOINT_CATALOGUE_PRODUCTS.map((product) => product.id);

    expect(ids).toEqual(
      expect.arrayContaining([
        "microsoft-defender",
        "crowdstrike-falcon",
        "sentinelone",
        "jamf-protect",
        "sophos",
        "eset",
        "trend-micro",
        "palo-alto-cortex-xdr",
      ]),
    );
  });

  it("verdicts a matching team id, a mismatch and an uncatalogued vendor", () => {
    const defender = ENDPOINT_CATALOGUE_PRODUCTS.find((p) => p.id === "microsoft-defender")!;
    const sentinel = ENDPOINT_CATALOGUE_PRODUCTS.find((p) => p.id === "sentinelone")!;

    expect(endpointSignatureStatus(defender, "UBF8T346G9")).toBe("verified");
    expect(endpointSignatureStatus(defender, "EVILTEAMID")).toBe("mismatch");
    expect(endpointSignatureStatus(defender, null)).toBe("mismatch");
    expect(endpointSignatureStatus(sentinel, "ANY")).toBe("unknown");
  });

  it("takes the product name from the catalogue, not the payload", () => {
    const resolved = resolveReportedEndpointProduct({
      name: "Totally Microsoft Defender",
      bundleId: "com.microsoft.wdav",
      version: "101.1",
      installed: true,
      running: true,
      teamId: "EVILTEAMID",
    });

    expect(resolved).toMatchObject({
      catalogueId: "microsoft-defender",
      known: true,
      name: "Microsoft Defender for Endpoint",
      vendor: "Microsoft",
      version: "101.1",
      signature: "mismatch",
    });
  });

  it("reports an unknown security-looking product without a vendor claim", () => {
    expect(looksLikeEndpointSecurityProduct("Acme Endpoint Protection")).toBe(true);
    expect(looksLikeEndpointSecurityProduct("Slack")).toBe(false);

    expect(
      resolveReportedEndpointProduct({ name: "Acme Endpoint Protection", running: true }),
    ).toMatchObject({
      catalogueId: null,
      known: false,
      name: "Acme Endpoint Protection",
      vendor: null,
      signature: "unknown",
    });
  });

  it("never calls an unknown or mismatched product protected", () => {
    const base = {
      product: "Acme Endpoint Protection",
      version: null,
      installed: true,
      running: true,
      source: "mattrax-agent" as const,
      lastCheckInAt: "2026-12-01T11:55:00.000Z",
      lastDetectionAt: null,
      lastDetectionSeverity: null,
    };

    expect(
      deriveSecurityPosture({ required: true, now, agent: { ...base, known: false } }).posture,
    ).toBe("unverified");
    expect(
      deriveSecurityPosture({
        required: true,
        now,
        agent: { ...base, known: true, signature: "mismatch" },
      }).posture,
    ).toBe("unverified");
    expect(
      deriveSecurityPosture({
        required: true,
        now,
        agent: { ...base, known: true, signature: "verified" },
      }).posture,
    ).toBe("protected");
  });
});
