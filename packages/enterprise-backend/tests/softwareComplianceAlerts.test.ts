import { Effect, Layer } from "effect";
import { FetchHttpClient } from "effect/http";
import { describe, expect, it } from "vitest";
import { Db } from "@mattrax/enterprise-core";
import { sealSecret } from "@mattrax/crypto";
import { WebhookDestinationPolicyTest } from "@mattrax/mdm-core/testing";
import {
  SOFTWARE_LICENCE_OVER_ALLOCATED_ACTION,
  SOFTWARE_LICENCE_UNUSED_ACTION,
  isUnusedLicence,
  runSoftwareComplianceAlertSweep,
} from "../src/Tenant/sweeps/softwareCompliance.ts";
import { makeDb, makeOrganization, runEffect } from "./helpers.js";

const DAY = 24 * 60 * 60 * 1000;
const now = new Date();
const usageDay = new Date(now.getTime() - DAY).toISOString().slice(0, 10);

const organization = (overrides: { applicationUsageEnabled?: boolean } = {}) =>
  makeOrganization({
    id: "org-1",
    name: "Org",
    slug: "org-1",
    ...overrides,
  });

const device = (id: string) => ({
  id,
  organizationId: "org-1",
  proto: "apple",
  status: "enrolled",
  name: id,
  osEdition: "macOS",
  enrolledAt: new Date(now.getTime() - 30 * DAY),
  lastSeenAt: now,
});

const installed = (deviceId: string, bundleId: string, name: string) => ({
  deviceId,
  organizationId: "org-1",
  bundleId,
  name,
  version: "1.0",
  shortVersion: null,
  publisher: null,
  bundleSize: null,
  dynamicSize: null,
  hasUpdateAvailable: false,
  isManaged: true,
  lastReportedAt: now,
});

const licence = (
  id: string,
  name: string,
  identifier: string,
  seatsOwned: number,
) => ({
  id,
  organizationId: "org-1",
  name,
  vendor: "Example Inc.",
  platform: "apple",
  identifier,
  licenseMetric: "per-device",
  seatsOwned,
  renewalAt: null,
  annualCostCents: null,
  currency: null,
  notes: null,
  createdAt: now,
  updatedAt: now,
});

const seed = () => {
  const db = makeDb();

  db.store.organization.push(organization());
  db.store.device.push(device("device-1"), device("device-2"));
  db.store.device_application.push(
    installed("device-1", "com.example.over", "Over App"),
    installed("device-2", "com.example.over", "Over App"),
    installed("device-1", "com.example.unused", "Unused App"),
    installed("device-1", "com.example.used", "Used App"),
  );
  db.store.application_usage_daily.push({
    deviceId: "device-1",
    organizationId: "org-1",
    bundleId: "com.example.used",
    name: "Used App",
    platform: "apple",
    day: usageDay,
    activeSeconds: 7_200,
    lastReportedAt: now,
  });
  db.store.licensed_software.push(
    licence("lic-over", "Over App", "com.example.over", 1),
    licence("lic-unused", "Unused App", "com.example.unused", 5),
    licence("lic-used", "Used App", "com.example.used", 1),
  );

  return db;
};

const run = (
  db: ReturnType<typeof makeDb>,
  options: Parameters<typeof runSoftwareComplianceAlertSweep>[0] = {},
) =>
  runEffect(
    runSoftwareComplianceAlertSweep({ now, ...options }).pipe(Effect.provideService(Db, db)),
  );

const alerts = (db: ReturnType<typeof makeDb>) =>
  db.store.audit_log
    .filter(
      (row: { action: string }) =>
        row.action === SOFTWARE_LICENCE_OVER_ALLOCATED_ACTION ||
        row.action === SOFTWARE_LICENCE_UNUSED_ACTION,
    )
    .map((row: { action: string; metadata: { licenceId: string } }) => ({
      action: row.action,
      licenceId: row.metadata.licenceId,
    }));

describe("software licence compliance alerts", () => {
  it("alerts over-allocated and unused titles once per cooldown", async () => {
    const db = seed();

    const first = await run(db);

    expect(first.softwareLicenceAlerts).toBe(2);
    expect(alerts(db)).toEqual(
      expect.arrayContaining([
        { action: SOFTWARE_LICENCE_OVER_ALLOCATED_ACTION, licenceId: "lic-over" },
        { action: SOFTWARE_LICENCE_UNUSED_ACTION, licenceId: "lic-unused" },
      ]),
    );

    // A second run inside the cooldown writes nothing.
    const second = await run(db);
    expect(second.softwareLicenceAlerts).toBe(0);
    expect(alerts(db)).toHaveLength(2);

    // After the cooldown the same issues are reported again.
    const later = await run(db, { now: new Date(now.getTime() + 8 * DAY) });
    expect(later.softwareLicenceAlerts).toBe(2);
    expect(alerts(db)).toHaveLength(4);
  });

  it("does not call an unknown or unmeasured title unused", async () => {
    const db = makeDb();
    db.store.organization.push(organization({ applicationUsageEnabled: false }));
    db.store.device.push(device("device-1"));
    db.store.device_application.push(
      installed("device-1", "com.example.unused", "Unused App"),
    );
    db.store.licensed_software.push(
      licence("lic-unused", "Unused App", "com.example.unused", 5),
    );

    const result = await run(db);

    expect(result.softwareLicenceAlerts).toBe(0);
    expect(alerts(db)).toEqual([]);
  });

  it("dispatches a webhook for each alert", async () => {
    const db = seed();
    const calls: Array<string> = [];
    const fetch: typeof globalThis.fetch = async () => {
      calls.push("called");

      return new Response("ok", { status: 200 });
    };

    db.store.webhook_endpoint.push({
      id: "wh-1",
      organizationId: "org-1",
      url: "https://hooks.example.com/mattrax",
      secret: await sealSecret("licence-alert-secret", "whsec_test_secret"),
      secretPrefix: "cret",
      description: null,
      eventFilters: [],
      enabled: true,
      lastDeliveryAt: null,
      lastDeliveryStatus: null,
      consecutiveFailures: 0,
      createdAt: now,
      updatedAt: now,
    });

    const transport = FetchHttpClient.layer.pipe(
      Layer.provide(Layer.succeed(FetchHttpClient.Fetch, fetch)),
    );
    const result = await Effect.runPromise(
      runSoftwareComplianceAlertSweep({
        now,
        webhookAuthSecret: "licence-alert-secret",
      }).pipe(
        Effect.provideService(Db, db),
        Effect.provide(transport),
        Effect.provide(WebhookDestinationPolicyTest),
      ) as Effect.Effect<
        { readonly softwareLicenceAlerts: number },
        never,
        never
      >,
    );

    expect(result.softwareLicenceAlerts).toBe(2);
    expect(calls).toHaveLength(2);
    expect(db.store.webhook_delivery).toHaveLength(2);
    expect(
      db.store.webhook_delivery.map((row: { event: string }) => row.event),
    ).toEqual(
      expect.arrayContaining(["software.licence_over_allocated", "software.licence_unused"]),
    );
  });
});

describe("isUnusedLicence", () => {
  it("requires a measured platform, seats and an old last use", () => {
    expect(
      isUnusedLicence({ status: "unknown", seatsOwned: 5, lastUsedAt: null }, "2026-09-01"),
    ).toBe(false);
    expect(
      isUnusedLicence({ status: "compliant", seatsOwned: 0, lastUsedAt: null }, "2026-09-01"),
    ).toBe(false);
    expect(
      isUnusedLicence({ status: "compliant", seatsOwned: 5, lastUsedAt: "2026-10-01" }, "2026-09-01"),
    ).toBe(false);
    expect(
      isUnusedLicence({ status: "compliant", seatsOwned: 5, lastUsedAt: "2026-08-01" }, "2026-09-01"),
    ).toBe(true);
    expect(
      isUnusedLicence({ status: "compliant", seatsOwned: 5, lastUsedAt: null }, "2026-09-01"),
    ).toBe(true);
  });
});
