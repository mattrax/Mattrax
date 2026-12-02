import { Effect, Layer } from "effect";
import { FetchHttpClient } from "effect/http";
import { describe, expect, it } from "vitest";
import { WebhookDestinationPolicyTest } from "@mattrax/mdm-core/testing";
import { makeEmailTransport } from "@mattrax/email";
import { sealSecret } from "@mattrax/crypto";
import { pruneSecurityEventsForOrganization, recordSecurityReport } from "@mattrax/enterprise-core";
import {
  createSecurityProvider,
  deviceSecurity,
  ingestSecurityWebhook,
  notifySecuritySignals,
  securityOverview,
} from "../src/Security/endpointSecurity.ts";
import { rowDeviceHealth } from "../src/Dashboard/dashboardQuery.ts";
import { makeDb, runEffect } from "./helpers.js";

const now = new Date("2026-12-01T12:00:00.000Z");

const organization = (id: string) => ({
  id,
  name: id,
  displayName: id,
  supportEmail: null,
});

const device = (id: string, organizationId: string) => ({
  id,
  organizationId,
  proto: "apple" as const,
  status: "enrolled" as const,
  name: "MacBook",
  osEdition: "macOS",
});

const settings = (
  organizationId: string,
  overrides: Record<string, string | number | boolean | null> = {},
) => ({
  organizationId,
  requireEndpointProtection: true,
  retentionDays: 90,
  notificationEmails: ["security@example.com"],
  createdByAccountId: null,
  updatedByAccountId: null,
  createdAt: now,
  updatedAt: now,
  ...overrides,
});

const providerRow = (overrides: Record<string, string | number | boolean | null> = {}) => ({
  id: "sec_1",
  organizationId: "org-1",
  kind: "jamf-protect" as const,
  name: "Jamf Protect",
  status: "active" as const,
  credentialSealed: null,
  credentialSuffix: null,
  ingestTokenHash: null,
  ingestTokenSuffix: null,
  pollUrl: null,
  lastReportAt: now,
  lastError: null,
  enabled: true,
  createdByAccountId: null,
  createdAt: now,
  updatedAt: now,
  ...overrides,
});

const event = (overrides: Record<string, string | number | boolean | null> = {}) => ({
  externalId: "det-1",
  threatName: "OSX.Evil",
  path: "/Applications/Evil.app",
  action: "quarantined" as const,
  severity: "critical" as const,
  occurredAt: "2026-12-01T11:59:00.000Z",
  ...overrides,
});

const sha256Hex = async (value: string) => {
  const digest = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(value));

  return [...new Uint8Array(digest)].map((byte) => byte.toString(16).padStart(2, "0")).join("");
};

describe("endpoint security ingestion", () => {
  it("stores agent state and dedupes a repeated detection", async () => {
    const db = makeDb({
      organization: [organization("org-1")],
      device: [device("device-1", "org-1")],
      security_settings: [settings("org-1")],
    });

    const first = await runEffect(
      recordSecurityReport({
        db,
        organizationId: "org-1",
        deviceId: "device-1",
        platform: "apple",
        agent: { product: "Jamf Protect", version: "2.1", installed: true, running: true },
        events: [event()],
        providerKind: "mattrax-agent",
        now,
      }),
    );

    expect(first).toMatchObject({ accepted: 1, duplicates: 0, rejected: 0, posture: "threat" });
    expect(db.store.security_agent).toHaveLength(1);
    expect(db.store.security_event).toHaveLength(1);
    expect(db.store.device![0]).toMatchObject({
      endpointSecurityProduct: "Jamf Protect",
      endpointSecurityInstalled: true,
      endpointSecurityRunning: true,
      endpointSecurityLastDetectionSeverity: "critical",
    });

    const second = await runEffect(
      recordSecurityReport({
        db,
        organizationId: "org-1",
        deviceId: "device-1",
        platform: "apple",
        agent: { product: "Jamf Protect", version: "2.2", installed: true, running: true },
        events: [event()],
        providerKind: "mattrax-agent",
        now: new Date(now.getTime() + 60_000),
      }),
    );

    expect(second).toMatchObject({ accepted: 0, duplicates: 1, rejected: 0 });
    expect(db.store.security_event).toHaveLength(1);
    expect(db.store.security_event![0]).toMatchObject({ occurrenceCount: 2 });
  });

  it("records valid events and rejects malformed ones without losing the agent report", async () => {
    const db = makeDb({
      organization: [organization("org-1")],
      device: [device("device-1", "org-1")],
      security_settings: [settings("org-1")],
    });

    const result = await runEffect(
      recordSecurityReport({
        db,
        organizationId: "org-1",
        deviceId: "device-1",
        platform: "apple",
        agent: { product: "Jamf Protect", installed: false, running: false },
        events: [event({ threatName: "   " }), event({ externalId: "det-2" })],
        providerKind: "mattrax-agent",
        now,
      }),
    );

    expect(result).toMatchObject({ accepted: 1, rejected: 1 });
    expect(db.store.security_agent![0]).toMatchObject({ installed: false, running: false });
    expect(db.store.security_event).toHaveLength(1);
  });

  it("scopes a provider webhook to its tenant and rejects another tenant's device", async () => {
    const token = "secwh_test_token";
    const db = makeDb({
      organization: [organization("org-1"), organization("org-2")],
      device: [device("device-1", "org-1"), device("device-2", "org-2")],
      security_settings: [settings("org-1"), settings("org-2")],
      security_provider: [providerRow({ ingestTokenHash: await sha256Hex(token) })],
    });

    const result = await runEffect(
      ingestSecurityWebhook({
        db,
        token,
        payload: { deviceId: "device-2", events: [event()] },
        now,
      }),
    );

    expect(result).toEqual({ ok: false, reason: "device_not_found" });
    expect(db.store.security_event ?? []).toHaveLength(0);

    const accepted = await runEffect(
      ingestSecurityWebhook({
        db,
        token,
        payload: {
          deviceId: "device-1",
          agent: { product: "Jamf Protect", installed: true, running: true },
          events: [event()],
        },
        now,
      }),
    );

    expect(accepted).toMatchObject({ ok: true, accepted: 1 });
    expect(db.store.security_event![0]).toMatchObject({
      organizationId: "org-1",
      deviceId: "device-1",
    });
  });

  it("counts unprotected devices and exposes the device card", async () => {
    const db = makeDb({
      organization: [organization("org-1")],
      device: [device("device-1", "org-1"), device("device-2", "org-1")],
      security_settings: [settings("org-1")],
      security_agent: [
        {
          deviceId: "device-1",
          organizationId: "org-1",
          platform: "apple",
          product: "Jamf Protect",
          version: "2.1",
          installed: true,
          running: true,
          source: "mattrax-agent",
          catalogueProductId: "jamf-protect",
          known: true,
          signature: "verified",
          lastCheckInAt: now,
          lastDetectionAt: null,
          lastDetectionSeverity: null,
          notifiedUnhealthyAt: null,
          createdAt: now,
          updatedAt: now,
        },
      ],
    });

    const overview = await runEffect(securityOverview({ db, organizationId: "org-1", now }));

    expect(overview.counts).toMatchObject({ total: 2, protected: 1, unprotected: 1 });
    expect(overview.unprotectedDevices[0]).toMatchObject({ id: "device-2" });

    const card = await runEffect(
      deviceSecurity({ db, organizationId: "org-1", deviceId: "device-1", now }),
    );

    expect(card).toMatchObject({ posture: "protected", required: true });
  });

  it("creates a provider and returns its ingest token once", async () => {
    const db = makeDb({
      organization: [organization("org-1")],
      device: [],
      security_settings: [settings("org-1")],
      security_provider: [],
    });

    const created = await runEffect(
      createSecurityProvider({
        db,
        organizationId: "org-1",
        accountId: "account-1",
        authSecret: "a".repeat(32),
        payload: { kind: "jamf-protect", name: "Jamf Protect" },
        now,
      }),
    );

    expect("id" in created && created.ingestToken).toBeTruthy();
    expect(db.store.security_provider).toHaveLength(1);
    expect(db.store.security_provider![0]).toMatchObject({
      name: "Jamf Protect",
      ingestTokenHash: await sha256Hex((created as { ingestToken: string }).ingestToken),
    });
  });

  it("prunes detections beyond the tenant's retention window", async () => {
    const db = makeDb({
      organization: [organization("org-1")],
      security_event: [
        {
          id: "sev_old",
          organizationId: "org-1",
          deviceId: "device-1",
          providerId: null,
          providerKind: "mattrax-agent",
          dedupeKey: "old",
          externalId: null,
          threatName: "Old",
          path: null,
          action: "blocked",
          severity: "low",
          occurredAt: new Date("2026-01-01T00:00:00.000Z"),
          receivedAt: new Date("2026-01-01T00:00:00.000Z"),
          product: null,
          productVersion: null,
          detail: null,
          occurrenceCount: 1,
          notifiedAt: now,
          createdAt: now,
          updatedAt: now,
        },
      ],
    });

    const deleted = await runEffect(
      pruneSecurityEventsForOrganization({
        db,
        organizationId: "org-1",
        retentionDays: 30,
        now,
      }),
    );

    expect(deleted).toBe(1);
    expect(db.store.security_event ?? []).toHaveLength(0);
  });

  it("delivers one webhook and email per new detection", async () => {
    const deliveries: Array<{ url: string; body: string }> = [];
    const fakeFetch = (async (input: RequestInfo | URL, init?: RequestInit) => {
      deliveries.push({ url: String(input), body: String(init?.body ?? "") });

      return new Response("ok", { status: 200 });
    }) as typeof globalThis.fetch;
    const transport = FetchHttpClient.layer.pipe(
      Layer.provide(Layer.succeed(FetchHttpClient.Fetch, fakeFetch)),
    );
    const db = makeDb({
      organization: [organization("org-1")],
      device: [device("device-1", "org-1")],
      security_settings: [settings("org-1")],
      security_event: [
        {
          id: "sev_1",
          organizationId: "org-1",
          deviceId: "device-1",
          providerId: null,
          providerKind: "mattrax-agent",
          dedupeKey: "det-1",
          externalId: "det-1",
          threatName: "OSX.Evil",
          path: "/Applications/Evil.app",
          action: "quarantined",
          severity: "critical",
          occurredAt: now,
          receivedAt: now,
          product: "Jamf Protect",
          productVersion: "2.1",
          detail: null,
          occurrenceCount: 1,
          notifiedAt: null,
          createdAt: now,
          updatedAt: now,
        },
      ],
      webhook_endpoint: [
        {
          id: "wh_1",
          organizationId: "org-1",
          url: "https://hooks.example.com/mattrax",
          secret: await sealSecret("a".repeat(32), "whsec_test"),
          secretPrefix: "test",
          description: null,
          eventFilters: [],
          enabled: true,
          lastDeliveryAt: null,
          lastDeliveryStatus: null,
          consecutiveFailures: 0,
          createdAt: now,
          updatedAt: now,
        },
      ],
    });

    const result = await runEffect(
      notifySecuritySignals({
        db,
        authSecret: "a".repeat(32),
        email: makeEmailTransport(async () => {}),
        now,
      }).pipe(Effect.provide(Layer.merge(transport, WebhookDestinationPolicyTest))),
    );

    expect(result).toEqual({ detections: 1, unhealthy: 0 });
    expect(deliveries).toHaveLength(1);
    expect(JSON.parse(deliveries[0]!.body).type).toBe("security.threat_detected");
    expect(db.store.security_event![0]).toMatchObject({ notifiedAt: now });
    expect(db.store.email_outbox).toHaveLength(1);
  });
});

describe("collector product reports", () => {
  it("stores each product and takes posture from the healthy catalogue match", async () => {
    const db = makeDb({
      organization: [organization("org-1")],
      device: [device("device-1", "org-1")],
      security_settings: [settings("org-1")],
    });

    const result = await runEffect(
      recordSecurityReport({
        db,
        organizationId: "org-1",
        deviceId: "device-1",
        platform: "apple",
        agent: {
          product: "Microsoft Defender for Endpoint",
          version: "101.1",
          installed: true,
          running: true,
          signature: "verified",
        },
        products: [
          {
            id: "microsoft-defender",
            name: "Microsoft Defender for Endpoint",
            bundleId: "com.microsoft.wdav",
            version: "101.1",
            installed: true,
            running: true,
            teamId: "UBF8T346G9",
          },
          {
            id: "sophos",
            name: "Sophos Endpoint",
            installed: true,
            running: false,
            teamId: "SOMEOTHER",
          },
        ],
        events: [],
        providerKind: "mattrax-agent",
        now,
      }),
    );

    expect(result.posture).toBe("protected");
    expect(db.store.security_agent![0]).toMatchObject({
      product: "Microsoft Defender for Endpoint",
      catalogueProductId: "microsoft-defender",
      signature: "verified",
      installed: true,
      running: true,
    });
    expect(db.store.device![0]).toMatchObject({
      endpointSecurityProduct: "Microsoft Defender for Endpoint",
      endpointSecuritySignature: "verified",
      endpointSecurityInstalled: true,
      endpointSecurityRunning: true,
    });
    expect(db.store.security_agent_product).toHaveLength(2);
    expect(db.store.security_agent_product).toEqual(
      expect.arrayContaining([
        expect.objectContaining({
          catalogueProductId: "microsoft-defender",
          signature: "verified",
          running: true,
        }),
        expect.objectContaining({
          catalogueProductId: "sophos",
          signature: "unknown",
          running: false,
        }),
      ]),
    );

    const view = await runEffect(
      deviceSecurity({ db, organizationId: "org-1", deviceId: "device-1", now }),
    );

    expect(view).toMatchObject({ posture: "protected" });
    expect(view?.products).toEqual(
      expect.arrayContaining([
        expect.objectContaining({
          catalogueId: "microsoft-defender",
          known: true,
          signature: "verified",
          running: true,
        }),
      ]),
    );
  });

  it("marks a mismatched signature unverified and adds a health reason", async () => {
    const db = makeDb({
      organization: [organization("org-1")],
      device: [device("device-1", "org-1")],
      security_settings: [settings("org-1")],
    });

    const result = await runEffect(
      recordSecurityReport({
        db,
        organizationId: "org-1",
        deviceId: "device-1",
        platform: "apple",
        agent: {
          product: "Microsoft Defender for Endpoint",
          installed: true,
          running: true,
          signature: "mismatch",
        },
        products: [
          {
            id: "microsoft-defender",
            name: "Microsoft Defender for Endpoint",
            bundleId: "com.microsoft.wdav",
            installed: true,
            running: true,
            teamId: "EVILTEAMID",
          },
        ],
        events: [],
        providerKind: "mattrax-agent",
        now,
      }),
    );

    expect(result.posture).toBe("unverified");
    expect(db.store.security_agent![0]).toMatchObject({ signature: "mismatch" });

    const health = rowDeviceHealth(db.store.device![0] as never, [], null, {
      endpointProtectionRequired: true,
    });

    expect(health.reasons.map((reason) => reason.code)).toContain(
      "endpoint_protection_unverified",
    );
  });

  it("keeps an unknown security product unverified, never protected", async () => {
    const db = makeDb({
      organization: [organization("org-1")],
      device: [device("device-1", "org-1")],
      security_settings: [settings("org-1")],
    });

    const result = await runEffect(
      recordSecurityReport({
        db,
        organizationId: "org-1",
        deviceId: "device-1",
        platform: "apple",
        agent: { product: "Acme Endpoint Protection", installed: true, running: true },
        products: [
          { name: "Acme Endpoint Protection", executable: "acme-agent", installed: true, running: true },
        ],
        events: [],
        providerKind: "mattrax-agent",
        now,
      }),
    );

    expect(result.posture).toBe("unverified");
    expect(db.store.security_agent![0]).toMatchObject({
      catalogueProductId: null,
      signature: "unknown",
    });
    expect(db.store.security_agent_product![0]).toMatchObject({
      catalogueProductId: null,
      name: "Acme Endpoint Protection",
      signature: "unknown",
    });
  });

  it("still accepts a provider report without a product inventory", async () => {
    const db = makeDb({
      organization: [organization("org-1")],
      device: [device("device-1", "org-1")],
      security_settings: [settings("org-1")],
    });

    const result = await runEffect(
      recordSecurityReport({
        db,
        organizationId: "org-1",
        deviceId: "device-1",
        platform: "apple",
        agent: { product: "SentinelOne", installed: true, running: true, source: "provider" },
        events: [],
        providerKind: "sentinelone",
        now,
      }),
    );

    // A summary-only provider report has no signature or inventory, so it is
    // recorded but never claims protection.
    expect(result.posture).toBe("unverified");
    expect(db.store.security_agent![0]).toMatchObject({
      product: "SentinelOne",
      signature: "unknown",
      catalogueProductId: "sentinelone",
      known: true,
    });
  });
});

const collectorAgent = (overrides: Record<string, string | number | boolean | Date | null> = {}) => ({
  deviceId: "device-1",
  organizationId: "org-1",
  platform: "apple",
  product: "Jamf Protect",
  version: "2.1",
  installed: true,
  running: true,
  source: "mattrax-agent",
  catalogueProductId: "jamf-protect",
  known: true,
  signature: "verified",
  lastCheckInAt: now,
  lastDetectionAt: null,
  lastDetectionSeverity: null,
  notifiedUnhealthyAt: null,
  createdAt: now,
  updatedAt: now,
  ...overrides,
});

describe("security evidence integrity", () => {
  it("keeps critical detections for the window when a later benign event arrives", async () => {
    const db = makeDb({
      organization: [organization("org-1")],
      device: [device("device-1", "org-1")],
      security_settings: [settings("org-1")],
    });
    const critical = event({ severity: "critical", occurredAt: now.toISOString() });

    await runEffect(
      recordSecurityReport({
        db,
        organizationId: "org-1",
        deviceId: "device-1",
        platform: "apple",
        agent: {
          product: "Jamf Protect",
          installed: true,
          running: true,
          signature: "verified",
        },
        products: [
          {
            id: "jamf-protect",
            name: "Jamf Protect",
            installed: true,
            running: true,
            teamId: "483DWKW443",
          },
        ],
        events: [critical],
        providerKind: "mattrax-agent",
        now,
      }),
    );

    const later = new Date(now.getTime() + 60 * 60 * 1000);
    const result = await runEffect(
      recordSecurityReport({
        db,
        organizationId: "org-1",
        deviceId: "device-1",
        platform: "apple",
        agent: {
          product: "Jamf Protect",
          installed: true,
          running: true,
          signature: "verified",
          checkedInAt: later.toISOString(),
        },
        products: [
          {
            id: "jamf-protect",
            name: "Jamf Protect",
            installed: true,
            running: true,
            teamId: "483DWKW443",
          },
        ],
        events: [event({ externalId: "benign-1", severity: "low", occurredAt: later.toISOString() })],
        providerKind: "mattrax-agent",
        now: later,
      }),
    );

    expect(result.posture).toBe("threat");
    expect(db.store.device![0]).toMatchObject({
      endpointSecurityLastDetectionSeverity: "critical",
    });
  });

  it("keeps the last detection across an event-less report", async () => {
    const db = makeDb({
      organization: [organization("org-1")],
      device: [device("device-1", "org-1")],
      security_settings: [settings("org-1")],
    });
    const report = {
      db,
      organizationId: "org-1",
      deviceId: "device-1",
      platform: "apple" as const,
      agent: { product: "Jamf Protect", installed: true, running: true },
      products: [
        {
          id: "jamf-protect",
          name: "Jamf Protect",
          installed: true,
          running: true,
          teamId: "483DWKW443",
        },
      ],
      providerKind: "mattrax-agent" as const,
      now,
    };

    await runEffect(
      recordSecurityReport({
        ...report,
        events: [event({ externalId: "low-1", severity: "low", occurredAt: now.toISOString() })],
      }),
    );

    await runEffect(
      recordSecurityReport({
        ...report,
        now: new Date(now.getTime() + 15 * 60 * 1000),
        events: [],
      }),
    );

    expect(db.store.device![0]).toMatchObject({
      endpointSecurityLastDetectionSeverity: "low",
    });
    expect(db.store.device![0]!.endpointSecurityLastDetectionAt).toEqual(now);
  });

  it("dedupes detections per device, not across a shared external id", async () => {
    const db = makeDb({
      organization: [organization("org-1")],
      device: [device("device-1", "org-1"), device("device-2", "org-1")],
      security_settings: [settings("org-1")],
    });
    const shared = event({ externalId: "shared-detection", occurredAt: now.toISOString() });

    for (const deviceId of ["device-1", "device-2"])
      await runEffect(
        recordSecurityReport({
          db,
          organizationId: "org-1",
          deviceId,
          platform: "apple",
          agent: { product: "Jamf Protect", installed: true, running: true },
          events: [shared],
          providerKind: "jamf-protect",
          providerId: "sec_1",
          now,
        }),
      );

    expect(db.store.security_event).toHaveLength(2);
    expect(new Set(db.store.security_event!.map((row) => row.deviceId))).toEqual(
      new Set(["device-1", "device-2"]),
    );
  });

  it("caps stored detections per device", async () => {
    const db = makeDb({
      organization: [organization("org-1")],
      device: [device("device-1", "org-1")],
      security_settings: [settings("org-1")],
    });

    const result = await runEffect(
      recordSecurityReport({
        db,
        organizationId: "org-1",
        deviceId: "device-1",
        platform: "apple",
        agent: { product: "Jamf Protect", installed: true, running: true },
        events: [
          event({ externalId: "a", occurredAt: "2026-12-01T10:00:00.000Z" }),
          event({ externalId: "b", occurredAt: "2026-12-01T10:01:00.000Z" }),
          event({ externalId: "c", occurredAt: "2026-12-01T10:02:00.000Z" }),
        ],
        providerKind: "mattrax-agent",
        now,
        maxEventsPerDevice: 2,
      }),
    );

    // Unnotified evidence is never dropped by the cap.
    expect(result.accepted).toBe(3);
    expect(db.store.security_event).toHaveLength(3);

    for (const row of db.store.security_event!) row.notifiedAt = now;

    await runEffect(
      recordSecurityReport({
        db,
        organizationId: "org-1",
        deviceId: "device-1",
        platform: "apple",
        agent: { product: "Jamf Protect", installed: true, running: true },
        events: [event({ externalId: "d", occurredAt: "2026-12-01T10:03:00.000Z" })],
        providerKind: "mattrax-agent",
        now,
        maxEventsPerDevice: 2,
      }),
    );

    // Oldest delivered rows are pruned; the new (unnotified) row remains.
    expect(db.store.security_event!.map((row) => row.externalId).sort()).toEqual(["c", "d"]);
  });

  it("applies a detection-only webhook to posture and device health", async () => {
    const token = "secwh_detection_only_token";
    const db = makeDb({
      organization: [organization("org-1")],
      device: [
        {
          ...device("device-1", "org-1"),
          endpointSecurityProduct: "Jamf Protect",
          endpointSecurityInstalled: true,
          endpointSecurityRunning: true,
          endpointSecuritySignature: "verified",
          endpointSecurityProductKnown: true,
          endpointSecurityCatalogueProductId: "jamf-protect",
          endpointSecurityCheckedInAt: now,
        },
      ],
      security_settings: [settings("org-1")],
      security_agent: [collectorAgent()],
      security_provider: [
        providerRow({
          ingestTokenHash: await sha256Hex(token),
          kind: "jamf-protect",
          name: "Jamf Protect",
        }),
      ],
    });

    await runEffect(
      ingestSecurityWebhook({
        db,
        token,
        payload: {
          deviceId: "device-1",
          events: [event({ externalId: "critical-1", occurredAt: now.toISOString() })],
        },
        now,
      }),
    );

    const agent = db.store.security_agent![0]!;
    expect(agent).toMatchObject({
      signature: "verified",
      known: true,
      installed: true,
      running: true,
      lastDetectionSeverity: "critical",
    });
    expect(db.store.device![0]).toMatchObject({
      endpointSecurityLastDetectionSeverity: "critical",
      endpointSecuritySignature: "verified",
      endpointSecurityInstalled: true,
      endpointSecurityRunning: true,
    });

    const card = await runEffect(
      deviceSecurity({ db, organizationId: "org-1", deviceId: "device-1", now }),
    );

    expect(card?.posture).toBe("threat");

    const health = rowDeviceHealth(db.store.device![0] as never, [], null, {
      endpointProtectionRequired: true,
    });

    expect(health.reasons.map((reason) => reason.code)).toContain("endpoint_threat_detected");
  });

  it("does not let a detection-only webhook rewrite the collector signature", async () => {
    const token = "secwh_preserve_token";
    const db = makeDb({
      organization: [organization("org-1")],
      device: [
        {
          ...device("device-1", "org-1"),
          endpointSecurityProduct: "Jamf Protect",
          endpointSecurityInstalled: true,
          endpointSecurityRunning: true,
          endpointSecuritySignature: "verified",
          endpointSecurityProductKnown: true,
          endpointSecurityCatalogueProductId: "jamf-protect",
          endpointSecurityCheckedInAt: now,
        },
      ],
      security_settings: [settings("org-1")],
      security_agent: [collectorAgent()],
      security_provider: [
        providerRow({
          ingestTokenHash: await sha256Hex(token),
          kind: "jamf-protect",
          name: "Jamf Protect",
        }),
      ],
    });

    const result = await runEffect(
      ingestSecurityWebhook({
        db,
        token,
        payload: { deviceId: "device-1", events: [event()] },
        now: new Date(now.getTime() + 60_000),
      }),
    );

    expect(result).toMatchObject({ ok: true, accepted: 1 });
    expect(db.store.security_agent).toHaveLength(1);
    expect(db.store.security_agent![0]).toMatchObject({
      product: "Jamf Protect",
      catalogueProductId: "jamf-protect",
      known: true,
      signature: "verified",
      installed: true,
      running: true,
      lastCheckInAt: now,
    });
    expect(db.store.device![0]).toMatchObject({
      endpointSecuritySignature: "verified",
      endpointSecurityProductKnown: true,
    });
  });

  it("does not let an unknown product hide a known stopped product", async () => {
    const db = makeDb({
      organization: [organization("org-1")],
      device: [device("device-1", "org-1")],
      security_settings: [settings("org-1")],
    });

    const result = await runEffect(
      recordSecurityReport({
        db,
        organizationId: "org-1",
        deviceId: "device-1",
        platform: "apple",
        agent: { product: "Acme Endpoint Protection", installed: true, running: true },
        products: [
          { name: "Acme Endpoint Protection", executable: "acme", installed: true, running: true },
          {
            id: "sophos",
            name: "Sophos Endpoint",
            installed: true,
            running: false,
          },
        ],
        events: [],
        providerKind: "mattrax-agent",
        now,
      }),
    );

    expect(result.posture).toBe("stopped");
    expect(db.store.device![0]).toMatchObject({
      endpointSecurityProduct: "Sophos Endpoint",
      endpointSecurityRunning: false,
    });
  });

  it("keeps an unhealthy episode alerted once even for threat and unverified postures", async () => {
    const db = makeDb({
      organization: [organization("org-1")],
      device: [device("device-1", "org-1")],
      security_settings: [settings("org-1")],
      security_agent: [
        collectorAgent({
          catalogueProductId: "sentinelone",
          known: true,
          signature: "unknown",
        }),
      ],
    });
    const runSweep = (at: Date) =>
      runEffect(
        notifySecuritySignals({ db, now: at }).pipe(
          Effect.provide(
            Layer.merge(FetchHttpClient.layer, WebhookDestinationPolicyTest),
          ),
        ),
      );

    expect(await runSweep(now)).toEqual({ detections: 0, unhealthy: 1 });
    // A new report in the same unhealthy state must not clear the guard.
    await runEffect(
      recordSecurityReport({
        db,
        organizationId: "org-1",
        deviceId: "device-1",
        platform: "apple",
        agent: {
          product: "SentinelOne",
          installed: true,
          running: true,
          signature: "unknown",
        },
        products: [
          { id: "sentinelone", name: "SentinelOne", installed: true, running: true },
        ],
        events: [],
        providerKind: "mattrax-agent",
        now: new Date(now.getTime() + 60_000),
      }),
    );

    expect(db.store.security_agent![0].notifiedUnhealthyAt).not.toBeNull();
    expect(await runSweep(new Date(now.getTime() + 2 * 60_000))).toEqual({
      detections: 0,
      unhealthy: 0,
    });

    // Recovery clears the guard so a later episode alerts again.
    await runEffect(
      recordSecurityReport({
        db,
        organizationId: "org-1",
        deviceId: "device-1",
        platform: "apple",
        agent: {
          product: "Jamf Protect",
          installed: true,
          running: true,
          signature: "verified",
        },
        products: [
          {
            id: "jamf-protect",
            name: "Jamf Protect",
            installed: true,
            running: true,
            teamId: "483DWKW443",
          },
        ],
        events: [],
        providerKind: "mattrax-agent",
        now: new Date(now.getTime() + 3 * 60_000),
      }),
    );

    expect(db.store.security_agent![0].notifiedUnhealthyAt).toBeNull();
  });

  it("does not repeat an alert for a verified agent with a critical detection", async () => {
    const db = makeDb({
      organization: [organization("org-1")],
      device: [device("device-1", "org-1")],
      security_settings: [settings("org-1")],
      security_agent: [
        collectorAgent({
          lastDetectionAt: now,
          lastDetectionSeverity: "critical",
        }),
      ],
    });
    const runSweep = (at: Date) =>
      runEffect(
        notifySecuritySignals({ db, now: at }).pipe(
          Effect.provide(Layer.merge(FetchHttpClient.layer, WebhookDestinationPolicyTest)),
        ),
      );

    expect(await runSweep(now)).toEqual({ detections: 0, unhealthy: 1 });
    expect(await runSweep(new Date(now.getTime() + 60 * 60 * 1000))).toEqual({
      detections: 0,
      unhealthy: 0,
    });
  });

  it("updates a provider summary while preserving collector signature evidence", async () => {
    const token = "secwh_summary_token";
    const db = makeDb({
      organization: [organization("org-1")],
      device: [device("device-1", "org-1")],
      security_settings: [settings("org-1")],
      security_agent: [
        collectorAgent({
          source: "provider",
          product: "SentinelOne",
          catalogueProductId: "sentinelone",
          signature: "unknown",
          known: true,
        }),
      ],
      security_provider: [
        providerRow({
          ingestTokenHash: await sha256Hex(token),
          kind: "jamf-protect",
          name: "Jamf Protect",
        }),
      ],
    });

    await runEffect(
      ingestSecurityWebhook({
        db,
        token,
        payload: {
          deviceId: "device-1",
          agent: {
            product: "SentinelOne",
            installed: true,
            running: false,
            source: "provider",
            checkedInAt: new Date(now.getTime() + 60_000).toISOString(),
          },
          events: [],
        },
        now: new Date(now.getTime() + 60_000),
      }),
    );

    // A provider-owned row is refreshed, not frozen; signature and catalogue
    // evidence still come from the catalogue/previous row.
    expect(db.store.security_agent![0]).toMatchObject({
      installed: true,
      running: false,
      signature: "unknown",
      known: true,
      catalogueProductId: "sentinelone",
    });
    expect(db.store.security_agent![0]!.lastCheckInAt).toEqual(
      new Date(now.getTime() + 60_000),
    );
  });

  it("does not alert when the tenant no longer requires endpoint protection", async () => {
    const db = makeDb({
      organization: [organization("org-1")],
      device: [device("device-1", "org-1")],
      security_settings: [settings("org-1", { requireEndpointProtection: false })],
      security_agent: [collectorAgent({ installed: false, running: false })],
    });

    const result = await runEffect(
      notifySecuritySignals({ db, now }).pipe(
        Effect.provide(Layer.merge(FetchHttpClient.layer, WebhookDestinationPolicyTest)),
      ),
    );

    expect(result.unhealthy).toBe(0);
    expect(db.store.security_agent![0].notifiedUnhealthyAt).toBeNull();
  });
});
