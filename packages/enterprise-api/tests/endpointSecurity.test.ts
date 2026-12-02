import { describe, expect, it } from "vitest";
import { Effect } from "effect";
import { HttpClient } from "effect/http";
import { scriptAgentToken } from "@mattrax/enterprise-domain";
import { createEnterpriseService } from "@mattrax/enterprise-api";
import { makeDb, makeTestEnterpriseConfig, makeTestR2, request, schema } from "./helpers.js";

const now = new Date("2026-12-01T12:00:00.000Z");
const authSecret = "endpoint-security-test-secret";

const httpClient = HttpClient.make(() => Effect.die(new Error("unexpected HTTP request in test")));

const runRequest = <A, E>(effect: Effect.Effect<A, E, any>) =>
  Effect.runPromise(
    effect.pipe(Effect.provideService(HttpClient.HttpClient, httpClient)) as Effect.Effect<
      A,
      E,
      never
    >,
  );

const user = {
  id: "user-1",
  name: "Owner",
  email: "owner@example.com",
  emailVerified: true,
  image: null,
  createdAt: now,
  updatedAt: now,
};

const organization = (id: string, name: string) => ({
  id,
  name,
  slug: name.toLowerCase(),
  requireMfa: false,
  scriptsEnabled: true,
  createdAt: now,
  updatedAt: now,
});

const device = (id: string, organizationId: string, name = "Mac") => ({
  id,
  organizationId,
  proto: "apple" as const,
  status: "enrolled" as const,
  name,
  osEdition: "macOS",
  enrolledAt: now,
  lastSeenAt: now,
});

const event = (id: string, organizationId: string, severity: string) => ({
  id,
  organizationId,
  deviceId: "device-1",
  providerId: null,
  providerKind: "mattrax-agent" as const,
  dedupeKey: id,
  externalId: id,
  threatName: "OSX.Evil",
  path: "/Applications/Evil.app",
  action: "quarantined" as const,
  severity: severity as "critical" | "low",
  occurredAt: now,
  receivedAt: now,
  product: "Jamf Protect",
  productVersion: "2.1",
  detail: null,
  occurrenceCount: 1,
  notifiedAt: now,
  createdAt: now,
  updatedAt: now,
});

const setup = () => {
  const db = makeDb({
    account: [user],
    organization: [organization("org-1", "Acme"), organization("org-2", "Other")],
    member: [
      {
        id: "member-1",
        organizationId: "org-1",
        accountId: user.id,
        role: "owner",
        customRoleId: null,
        createdAt: now,
        updatedAt: now,
      },
    ],
    device: [device("device-1", "org-1"), device("device-2", "org-2", "Other Mac")],
    security_settings: [
      {
        organizationId: "org-1",
        requireEndpointProtection: true,
        retentionDays: 90,
        notificationEmails: [],
        createdByAccountId: null,
        updatedByAccountId: null,
        createdAt: now,
        updatedAt: now,
      },
    ],
    security_event: [event("sev_1", "org-1", "critical"), event("sev_2", "org-2", "critical")],
    security_provider: [
      {
        id: "sec_2",
        organizationId: "org-2",
        kind: "jamf-protect",
        name: "Other provider",
        status: "active",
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
      },
    ],
  });

  const auth = {
    requireUser: () => Effect.succeed({ user, apiToken: undefined }),
    requireStepUp: () => Effect.void,
    listApiTokens: () => Effect.succeed({ tokens: [] }),
    createApiToken: () => Effect.die("not used"),
    revokeApiToken: () => Effect.succeed({ status: "ok" }),
    requestEmailChange: () => Effect.succeed({ status: "ok" }),
    verifyEmailChange: () => Effect.succeed({ status: "ok" }),
  };

  const service = createEnterpriseService(
    makeTestEnterpriseConfig({
      db,
      schema,
      origin: "https://enterprise.test",
      r2: makeTestR2(),
      auth: auth as never,
      authSecret,
    }),
  );

  return { db, service, headers: { cookie: "mattrax_session=test" } };
};

describe("endpoint security API", () => {
  it("returns only the caller's tenant data", async () => {
    const { service, headers } = setup();

    const overview = await runRequest(service.getSecurityOverview(request(headers), "org-1"));

    expect(overview.counts.total).toBe(1);
    expect(overview.providers).toHaveLength(0);
    expect(overview.recentEvents.map((entry) => entry.id)).toEqual(["sev_1"]);
    expect(overview.settings.requireEndpointProtection).toBe(true);
  });

  it("rejects a device from another tenant", async () => {
    const { service, headers } = setup();

    const result = await runRequest(
      Effect.flip(service.getDeviceSecurity(request(headers), "org-1", "device-2")),
    );

    expect((result as { _tag?: string })._tag).toBe("EnterpriseNotFound");
  });

  it("audits a policy change and applies retention", async () => {
    const { db, service, headers } = setup();

    const updated = await runRequest(
      service.patchSecuritySettings(request(headers), "org-1", { retentionDays: 30 }),
    );

    expect(updated).toMatchObject({ retentionDays: 30, requireEndpointProtection: true });
    expect(
      db.store.audit_log?.filter((row) => row.action === "security.settings_updated"),
    ).toHaveLength(1);
  });

  it("accepts a signed agent report and reports dedupe counts", async () => {
    const { db, service } = setup();
    const token = await scriptAgentToken("device-1", authSecret);
    const report = {
      product: "Jamf Protect",
      version: "2.1",
      installed: true,
      running: true,
      checkedInAt: now.toISOString(),
      events: [
        {
          externalId: "det-1",
          threatName: "OSX.Evil",
          action: "quarantined" as const,
          severity: "critical" as const,
          occurredAt: now.toISOString(),
        },
      ],
    };

    const first = await runRequest(
      service.reportSecurityAgent(request({ authorization: `Bearer ${token}` }), report),
    );

    expect(first).toMatchObject({ accepted: 1, duplicates: 0 });
    expect(db.store.security_agent).toHaveLength(1);
    expect(db.store.security_event).toHaveLength(3);

    const second = await runRequest(
      service.reportSecurityAgent(request({ authorization: `Bearer ${token}` }), report),
    );

    expect(second).toMatchObject({ accepted: 0, duplicates: 1 });
    expect(db.store.security_event).toHaveLength(3);
  });

  it("accepts a collector product inventory and exposes it in the device panel", async () => {
    const { db, service, headers } = setup();
    const token = await scriptAgentToken("device-1", authSecret);

    const result = await runRequest(
      service.reportSecurityAgent(request({ authorization: `Bearer ${token}` }), {
        product: "Microsoft Defender for Endpoint",
        version: "101.1",
        installed: true,
        running: true,
        signature: "verified",
        checkedInAt: now.toISOString(),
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
        ],
        events: [],
      }),
    );

    expect(result).toMatchObject({ accepted: 0, duplicates: 0, rejected: 0 });
    expect(db.store.security_agent![0]).toMatchObject({
      catalogueProductId: "microsoft-defender",
      signature: "verified",
      known: true,
    });

    const view = await runRequest(
      service.getDeviceSecurity(request(headers), "org-1", "device-1"),
    );

    expect(view).toMatchObject({ posture: "protected" });
    expect(view.products).toEqual(
      expect.arrayContaining([
        expect.objectContaining({
          catalogueId: "microsoft-defender",
          name: "Microsoft Defender for Endpoint",
          known: true,
          running: true,
          signature: "verified",
        }),
      ]),
    );
  });

  it("scopes a device token report to the device's own tenant", async () => {
    const { db, service } = setup();
    const token = await scriptAgentToken("device-2", authSecret);

    await runRequest(
      service.reportSecurityAgent(request({ authorization: `Bearer ${token}` }), {
        product: "Jamf Protect",
        installed: true,
        running: true,
        signature: "verified",
        products: [
          {
            id: "jamf-protect",
            name: "Jamf Protect",
            installed: true,
            running: true,
            teamId: "483DWKW443",
          },
        ],
        events: [
          {
            externalId: "foreign-detection",
            threatName: "OSX.Evil",
            action: "quarantined",
            severity: "critical",
            occurredAt: now.toISOString(),
          },
        ],
      }),
    );

    expect(db.store.security_agent).toHaveLength(1);
    expect(db.store.security_agent![0]).toMatchObject({
      deviceId: "device-2",
      organizationId: "org-2",
    });
    expect(
      db.store.security_event!.find((row) => row.externalId === "foreign-detection"),
    ).toMatchObject({
      deviceId: "device-2",
      organizationId: "org-2",
    });
  });

  it("rejects a product inventory that claims running without installed", async () => {
    const { service } = setup();
    const token = await scriptAgentToken("device-1", authSecret);

    const result = await runRequest(
      Effect.flip(
        service.reportSecurityAgent(request({ authorization: `Bearer ${token}` }), {
          product: "Microsoft Defender for Endpoint",
          installed: true,
          running: true,
          products: [
            {
              name: "Microsoft Defender for Endpoint",
              installed: false,
              running: true,
            },
          ],
        }),
      ),
    );

    expect((result as { _tag?: string })._tag).toBe("EnterpriseBadRequest");
  });

  it("filters detections and refuses an unsigned agent report", async () => {
    const { service, headers } = setup();

    const list = await runRequest(
      service.listSecurityEvents(request(headers), "org-1", { severity: "low" }),
    );

    expect(list.events).toHaveLength(0);

    const result = await runRequest(
      Effect.flip(
        service.reportSecurityAgent(request(), {
          product: "Jamf Protect",
          installed: true,
          running: true,
          events: [],
        }),
      ),
    );

    expect((result as { _tag?: string })._tag).toBe("EnterpriseUnauthorized");
  });
});
