import { Effect } from "effect";
import { describe, expect, it } from "vitest";
import { AzureGraphRequestFailed } from "@mattrax/azure-graph";
import { OS_UPDATE_SYSTEM_POLICY_KEY } from "@mattrax/enterprise-domain";
import type { EntraComplianceGraph } from "../src/Compliance/entraCompliance.ts";
import {
  ENTRA_COMPLIANCE_WEBHOOK_EVENT,
  entraComplianceRetryDelayMs,
  previewTenantEntraCompliance,
  runScheduledEntraCompliance,
  syncTenantEntraCompliance,
} from "../src/Compliance/entraCompliance.ts";
import { schema as s } from "../src/schema.ts";
import type { EnterpriseDevice } from "../src/schema.ts";
import { defaultTables, makeDb } from "./helpers.js";

const now = new Date("2026-11-20T12:00:00.000Z");

const device = (
  db: ReturnType<typeof makeDb>,
  organizationId: string,
  overrides: Partial<EnterpriseDevice> = {},
) =>
  db.store.device.push({
    id: "device-1",
    organizationId,
    proto: "win",
    status: "enrolled",
    name: "Laptop",
    model: "Surface",
    modelIdentifier: null,
    serial: "SERIAL-1",
    enrolledAt: now,
    lastSeenAt: new Date(),
    notes: null,
    assetTag: null,
    physicalName: null,
    physicalNameAt: null,
    namePushEnabled: null,
    appliedName: null,
    appliedNameAt: null,
    lockScreenMessage: null,
    lockScreenIncludeAssetTag: null,
    appliedLockScreenMessage: null,
    appliedLockScreenAssetTag: null,
    appliedLockScreenName: null,
    queuedLockScreenName: null,
    queuedLockScreenDigest: null,
    queuedLockScreenAt: null,
    appliedLockScreenAt: null,
    vendor: null,
    osEdition: null,
    osVersion: "11.0",
    osBuild: "22631",
    diskTotal: null,
    diskUsed: null,
    fileVaultEnabled: null,
    batteryHealth: null,
    capabilities: null,
    passcodePresent: null,
    passcodeCompliant: null,
    osUpdateInstallState: null,
    osUpdatePendingVersion: null,
    osUpdatePendingBuild: null,
    osUpdateFailureReason: null,
    osUpdateFailureCount: null,
    osUpdateFailedAt: null,
    securityLockdownMode: null,
    managedCertificateCount: null,
    managedCertificates: null,
    managementApps: null,
    modelNumber: null,
    bitLockerEnabled: true,
    bitLockerStatus: 0,
    tpmVersion: "2.0",
    secureBootState: 1,
    domainName: "corp.example",
    entraDeviceId: "aad-device-1",
    securityUpdatedAt: null,
    ...overrides,
  });

const configure = (
  db: ReturnType<typeof makeDb>,
  organizationId: string,
  overrides: Partial<typeof s.entraComplianceConfig.$inferSelect> = {},
) => {
  db.store.sso_config.push({
    organizationId,
    enabled: true,
    azureTenantId: "11111111-1111-1111-1111-111111111111",
    autoProvision: true,
    requireMfa: false,
    createdAt: now,
    updatedAt: now,
  });
  db.store.entra_compliance_config.push({
    organizationId,
    enabled: true,
    platforms: ["windows"],
    compliantHealthLevels: ["healthy"],
    includeOsPolicy: false,
    unknownIsNonCompliant: false,
    gracePeriodMinutes: 0,
    reportWebhook: false,
    reportWindowsGraph: true,
    windowsGraphAcknowledged: true,
    syncIntervalMinutes: 60,
    lastRunAt: null,
    lastError: null,
    nextSyncAt: null,
    lastCounts: null,
    createdAt: now,
    updatedAt: now,
    ...overrides,
  });
};

const fakeGraph = (
  options: {
    readonly match?: boolean;
    readonly failure?: boolean;
  } = {},
) => {
  const calls: Array<{ readonly tenantId: string; readonly deviceId: string }> = [];
  const patches: Array<{
    readonly tenantId: string;
    readonly objectId: string;
    readonly isCompliant: boolean;
    readonly isManaged: boolean;
  }> = [];

  const graph: EntraComplianceGraph = {
    findEntraDeviceByAzureAdDeviceId: (tenantId: string, azureAdDeviceId: string) =>
      Effect.suspend(() => {
        if (options.failure)
          return Effect.fail(
            new AzureGraphRequestFailed({ message: "Graph is down", status: 503 }),
          );

        calls.push({ tenantId, deviceId: azureAdDeviceId });

        return Effect.succeed(options.match === false ? null : { id: "entra-object-1" });
      }),
    setEntraDeviceCompliance: (
      tenantId: string,
      objectId: string,
      input: { readonly isCompliant: boolean; readonly isManaged: boolean },
    ) =>
      Effect.sync(() => {
        patches.push({ tenantId, objectId, ...input });
      }),
  };

  return { graph, calls, patches };
};

const run = <A, E>(effect: Effect.Effect<A, E, never>) => Effect.runPromise(effect);

describe("Entra compliance reporting", () => {
  it("does nothing for a tenant that never configured reporting", async () => {
    const db = makeDb();
    device(db, "org-1");
    const { graph, calls, patches } = fakeGraph();

    const outcome = await run(
      syncTenantEntraCompliance({ db, organizationId: "org-1", graph, now }),
    );

    expect(outcome).toMatchObject({ status: "disabled" });
    expect(calls).toEqual([]);
    expect(patches).toEqual([]);
    expect(db.store.entra_compliance_device).toEqual([]);
  });

  it("pushes a Windows transition to Graph once and records the state", async () => {
    const db = makeDb();
    configure(db, "org-1");
    device(db, "org-1");
    const { graph, calls, patches } = fakeGraph();

    const first = await run(syncTenantEntraCompliance({ db, organizationId: "org-1", graph, now }));

    expect(first).toMatchObject({ status: "ok", evaluated: 1, changed: 1, reported: 1, failed: 0 });
    expect(calls).toEqual([
      { tenantId: "11111111-1111-1111-1111-111111111111", deviceId: "aad-device-1" },
    ]);
    expect(patches).toEqual([
      {
        tenantId: "11111111-1111-1111-1111-111111111111",
        objectId: "entra-object-1",
        isCompliant: true,
        isManaged: true,
      },
    ]);
    expect(db.store.entra_compliance_device[0]).toMatchObject({
      organizationId: "org-1",
      deviceId: "device-1",
      lastState: "compliant",
      attempts: 0,
    });
    expect(
      db.store.audit_log.filter((row: any) => row.action === "entra.compliance_reported"),
    ).toHaveLength(1);

    const second = await run(
      syncTenantEntraCompliance({ db, organizationId: "org-1", graph, now }),
    );

    expect(second).toMatchObject({ status: "ok", changed: 0, reported: 0, skipped: 1 });
    expect(patches).toHaveLength(1);
  });

  it("reports the downgrade when the device stops being managed", async () => {
    const db = makeDb();
    configure(db, "org-1");
    device(db, "org-1");
    const { graph, patches } = fakeGraph();

    await run(syncTenantEntraCompliance({ db, organizationId: "org-1", graph, now }));
    db.store.device[0]!.status = "unenrolled";

    const outcome = await run(
      syncTenantEntraCompliance({ db, organizationId: "org-1", graph, now }),
    );

    expect(outcome).toMatchObject({ changed: 1, reported: 1 });
    expect(patches.at(-1)).toMatchObject({ isCompliant: false, isManaged: false });
    expect(db.store.entra_compliance_device[0]!.lastState).toBe("non-compliant");
  });

  it("does not turn an unknown state into a Graph blocking update", async () => {
    const db = makeDb();
    configure(db, "org-1");
    device(db, "org-1", { status: undefined });
    const { graph, patches } = fakeGraph();

    const outcome = await run(
      syncTenantEntraCompliance({ db, organizationId: "org-1", graph, now }),
    );

    expect(outcome).toMatchObject({ status: "ok", skipped: 1, reported: 0 });
    expect(patches).toEqual([]);
    expect(db.store.entra_compliance_device).toEqual([]);

    // Repeating a no-channel, no-transition state must not create a row or
    // call Graph again; this is the idempotent path for unsupported states.
    const again = await run(
      syncTenantEntraCompliance({ db, organizationId: "org-1", graph, now }),
    );
    expect(again).toMatchObject({ status: "ok", skipped: 1, reported: 0 });
    expect(patches).toEqual([]);
    expect(db.store.entra_compliance_device).toEqual([]);
  });

  it("records a failed delivery and backs off before retrying", async () => {
    const db = makeDb();
    configure(db, "org-1");
    device(db, "org-1");
    const { graph } = fakeGraph({ failure: true });

    const failed = await run(
      syncTenantEntraCompliance({ db, organizationId: "org-1", graph, now }),
    );

    expect(failed).toMatchObject({ status: "ok", failed: 1, reported: 0 });
    const row = db.store.entra_compliance_device[0]!;

    expect(row.attempts).toBe(1);
    expect(row.lastError).toContain("Graph");
    expect(row.nextAttemptAt).toEqual(new Date(now.getTime() + entraComplianceRetryDelayMs(1)));

    const early = await run(
      syncTenantEntraCompliance({
        db,
        organizationId: "org-1",
        graph,
        now: new Date(now.getTime() + 1_000),
      }),
    );
    expect(early).toMatchObject({ status: "ok", skipped: 1, failed: 0 });

    const retried = await run(
      syncTenantEntraCompliance({
        db,
        organizationId: "org-1",
        graph,
        now: new Date(now.getTime() + 31_000),
      }),
    );
    expect(retried).toMatchObject({ status: "ok", failed: 1 });
    expect(db.store.entra_compliance_device[0]!.attempts).toBe(2);
  });

  it("skips a Windows device with no Entra device object instead of claiming success", async () => {
    const db = makeDb();
    configure(db, "org-1");
    device(db, "org-1");
    const { graph, patches } = fakeGraph({ match: false });

    const outcome = await run(
      syncTenantEntraCompliance({ db, organizationId: "org-1", graph, now }),
    );

    expect(outcome).toMatchObject({ status: "ok", failed: 1, reported: 0 });
    expect(patches).toEqual([]);
    expect(db.store.entra_compliance_device[0]!.lastError).toContain("No Entra device object");
  });

  it("keeps tenants isolated in preview and scheduled runs", async () => {
    const db = makeDb();
    configure(db, "org-1");
    configure(db, "org-2", { reportWebhook: false });
    device(db, "org-1");
    device(db, "org-2", {
      id: "device-2",
      name: "Other",
      serial: "SERIAL-2",
      entraDeviceId: "aad-2",
    });
    const { graph, calls } = fakeGraph();

    const preview = await run(previewTenantEntraCompliance({ db, organizationId: "org-1", now }));

    expect(preview.devices.map((item) => item.deviceId)).toEqual(["device-1"]);

    const scheduled = await run(runScheduledEntraCompliance({ db, graph, now, concurrency: 1 }));

    expect(scheduled).toMatchObject({ due: 2, succeeded: 2 });
    expect(calls.map((call) => call.tenantId).sort()).toEqual([
      "11111111-1111-1111-1111-111111111111",
      "11111111-1111-1111-1111-111111111111",
    ]);
    expect(
      db.store.entra_compliance_device.filter((row: any) => row.organizationId === "org-1"),
    ).toHaveLength(1);
    expect(
      db.store.entra_compliance_device.filter((row: any) => row.organizationId === "org-2"),
    ).toHaveLength(1);
  });

  it("resets the grace clock after a recovery so a later failure gets a fresh window", async () => {
    const db = makeDb();
    configure(db, "org-1", { gracePeriodMinutes: 60 });
    device(db, "org-1", { status: "unenrolled" });
    const { graph, patches } = fakeGraph();

    const first = await run(syncTenantEntraCompliance({ db, organizationId: "org-1", graph, now }));
    expect(first).toMatchObject({ reported: 1 });
    expect(db.store.entra_compliance_device[0]!.lastState).toBe("compliant");
    expect(db.store.entra_compliance_device[0]!.nonCompliantSince).toEqual(now);
    const firstSince = db.store.entra_compliance_device[0]!.nonCompliantSince;

    db.store.device[0]!.status = "enrolled";
    const recovered = await run(
      syncTenantEntraCompliance({
        db,
        organizationId: "org-1",
        graph,
        now: new Date(now.getTime() + 5 * 60_000),
      }),
    );
    expect(recovered).toMatchObject({ changed: 0, reported: 0 });
    expect(db.store.entra_compliance_device[0]!.nonCompliantSince).toBeNull();

    db.store.device[0]!.status = "unenrolled";
    const failedAgain = await run(
      syncTenantEntraCompliance({
        db,
        organizationId: "org-1",
        graph,
        now: new Date(now.getTime() + 10 * 60_000),
      }),
    );

    expect(failedAgain).toMatchObject({ reported: 0 });
    expect(db.store.entra_compliance_device[0]!.lastState).toBe("compliant");
    expect(db.store.entra_compliance_device[0]!.nonCompliantSince).not.toEqual(firstSince);

    const afterGrace = await run(
      syncTenantEntraCompliance({
        db,
        organizationId: "org-1",
        graph,
        now: new Date(now.getTime() + 71 * 60_000),
      }),
    );
    expect(afterGrace).toMatchObject({ reported: 1 });
    expect(db.store.entra_compliance_device[0]!.lastState).toBe("non-compliant");
    expect(patches).toHaveLength(2);
  });

  it("fails closed when the tenant has no Entra tenant id", async () => {
    const db = makeDb();
    // Config only; no sso_config row.
    configure(db, "org-1");
    db.store.sso_config.length = 0;
    device(db, "org-1");
    const { graph, calls } = fakeGraph();

    const outcome = await run(
      syncTenantEntraCompliance({ db, organizationId: "org-1", graph, now }),
    );

    expect(outcome).toMatchObject({ status: "not_configured" });
    expect(calls).toEqual([]);
  });

  it("refuses an AAD device id claimed by another Mattrax device", async () => {
    const db = makeDb();
    configure(db, "org-1");
    device(db, "org-1");
    device(db, "org-1", { id: "device-2", name: "Second", serial: "SERIAL-2" });
    const { graph, patches } = fakeGraph();

    const outcome = await run(
      syncTenantEntraCompliance({ db, organizationId: "org-1", graph, now }),
    );

    expect(outcome).toMatchObject({ status: "ok", failed: 2, reported: 0 });
    expect(patches).toEqual([]);
    for (const row of db.store.entra_compliance_device)
      expect(row.lastError).toContain("already claims");
  });

  it("keeps the transition open when Graph fails but the webhook succeeds", async () => {
    const db = makeDb();
    configure(db, "org-1", { reportWindowsGraph: true, reportWebhook: true });
    device(db, "org-1");
    db.store.webhook_endpoint.push({
      id: "webhook-1",
      organizationId: "org-1",
      url: "https://hooks.example.com/entra",
      secret: "sealed",
      secretPrefix: "whsec_test",
      description: null,
      eventFilters: [ENTRA_COMPLIANCE_WEBHOOK_EVENT],
      enabled: true,
      lastDeliveryAt: null,
      lastDeliveryStatus: null,
      consecutiveFailures: 0,
      createdAt: now,
      updatedAt: now,
    });
    const failing = fakeGraph({ failure: true });

    const first = await run(
      syncTenantEntraCompliance({
        db,
        organizationId: "org-1",
        graph: failing.graph,
        authSecret: "test-secret",
        now,
      }),
    );

    expect(first).toMatchObject({ status: "ok", failed: 1, reported: 0 });
    expect(db.store.entra_compliance_device[0]!.lastState).toBeUndefined();
    expect(db.store.entra_compliance_device[0]!.attempts).toBe(1);
    expect(db.store.entra_compliance_device[0]!.lastError).toContain("graph:");
    expect(db.store.webhook_delivery).toHaveLength(1);

    const succeeding = fakeGraph();
    const retried = await run(
      syncTenantEntraCompliance({
        db,
        organizationId: "org-1",
        graph: succeeding.graph,
        authSecret: "test-secret",
        now: new Date(now.getTime() + 31_000),
      }),
    );

    expect(retried).toMatchObject({ status: "ok", failed: 0, reported: 1 });
    expect(db.store.entra_compliance_device[0]).toMatchObject({
      lastState: "compliant",
      attempts: 0,
      lastError: null,
    });
    // Only the failed Graph channel retried; the webhook already held it.
    expect(db.store.webhook_delivery).toHaveLength(1);
  });

  it("locks a tenant while a run owns the slot and takes over a stale lock", async () => {
    const db = makeDb();
    configure(db, "org-1");
    device(db, "org-1");
    const { graph, patches } = fakeGraph();

    db.store.entra_compliance_config[0]!.lockedAt = now;
    const locked = await run(
      syncTenantEntraCompliance({ db, organizationId: "org-1", graph, now }),
    );
    expect(locked).toMatchObject({ status: "locked" });
    expect(patches).toEqual([]);

    db.store.entra_compliance_config[0]!.lockedAt = new Date(now.getTime() - 16 * 60_000);
    const acquired = await run(
      syncTenantEntraCompliance({ db, organizationId: "org-1", graph, now }),
    );
    expect(acquired).toMatchObject({ status: "ok", reported: 1 });
    expect(db.store.entra_compliance_config[0]!.lockedAt).toBeNull();
  });

  it("publishes a transition to a subscribed webhook and stays quiet when unchanged", async () => {
    const db = makeDb();
    configure(db, "org-1", { reportWindowsGraph: false, reportWebhook: true });
    device(db, "org-1");
    db.store.webhook_endpoint.push({
      id: "webhook-1",
      organizationId: "org-1",
      url: "https://hooks.example.com/entra",
      secret: "sealed",
      secretPrefix: "whsec_test",
      description: null,
      eventFilters: [ENTRA_COMPLIANCE_WEBHOOK_EVENT],
      enabled: true,
      lastDeliveryAt: null,
      lastDeliveryStatus: null,
      consecutiveFailures: 0,
      createdAt: now,
      updatedAt: now,
    });

    const first = await run(
      syncTenantEntraCompliance({
        db,
        organizationId: "org-1",
        authSecret: "test-secret",
        now,
      }),
    );

    expect(first).toMatchObject({ status: "ok", reported: 1 });
    expect(db.store.webhook_delivery).toHaveLength(1);
    expect(db.store.webhook_delivery[0]).toMatchObject({
      event: ENTRA_COMPLIANCE_WEBHOOK_EVENT,
      organizationId: "org-1",
      status: "failed",
      attempt: 0,
    });
    expect(db.store.webhook_delivery[0]!.payload).toMatchObject({
      data: {
        schemaVersion: 1,
        compliance: { state: "compliant" },
        device: { id: "device-1", platform: "windows" },
      },
    });

    const second = await run(
      syncTenantEntraCompliance({
        db,
        organizationId: "org-1",
        authSecret: "test-secret",
        now,
      }),
    );

    expect(second).toMatchObject({ changed: 0, reported: 0, skipped: 1 });
    expect(db.store.webhook_delivery).toHaveLength(1);
  });

  it("does not mark a report successful when no webhook subscribes and Graph is off", async () => {
    const db = makeDb();
    configure(db, "org-1", { reportWindowsGraph: false, reportWebhook: true });
    device(db, "org-1");

    const outcome = await run(
      syncTenantEntraCompliance({
        db,
        organizationId: "org-1",
        authSecret: "test-secret",
        now,
      }),
    );

    expect(outcome).toMatchObject({ status: "ok", reported: 0, skipped: 1 });
    expect(db.store.entra_compliance_device).toEqual([]);
  });
});

describe("Entra compliance ordered rules in the reporting pipeline", () => {
  it("refuses every Graph write until the tenant acknowledges an approved MDM app", async () => {
    const db = makeDb();
    configure(db, "org-1", { windowsGraphAcknowledged: false });
    device(db, "org-1");
    const { graph, calls, patches } = fakeGraph();

    const first = await run(
      syncTenantEntraCompliance({ db, organizationId: "org-1", graph, now }),
    );

    expect(first).toMatchObject({ status: "ok", evaluated: 1, changed: 0, reported: 0, skipped: 1 });
    expect(calls).toEqual([]);
    expect(patches).toEqual([]);
    expect(db.store.entra_compliance_device).toEqual([]);

    db.store.entra_compliance_config[0]!.windowsGraphAcknowledged = true;
    const acknowledged = await run(
      syncTenantEntraCompliance({ db, organizationId: "org-1", graph, now }),
    );

    expect(acknowledged).toMatchObject({ status: "ok", changed: 1, reported: 1, skipped: 0 });
    expect(patches).toEqual([
      {
        tenantId: "11111111-1111-1111-1111-111111111111",
        objectId: "entra-object-1",
        isCompliant: true,
        isManaged: true,
      },
    ]);
  });

  it("evaluates attributes, applications and disk evidence in rule order", async () => {
    const db = makeDb();
    configure(db, "org-1", {
      reportWindowsGraph: false,
      reportWebhook: true,
      rules: [
        { id: "diskSpace", enabled: true, graceMinutes: 0, threshold: 10 },
        { id: "firewall", enabled: true, graceMinutes: 0 },
        { id: "requiredApp", enabled: true, graceMinutes: 0, target: "com.example.app" },
        { id: "managed", enabled: true, graceMinutes: 0 },
      ],
    });
    device(db, "org-1", { diskTotal: String(100n * 1024n ** 3n), diskUsed: String(95n * 1024n ** 3n) });
    db.store.device_application.push({
      organizationId: "org-1",
      deviceId: "device-1",
      bundleId: "com.example.app",
      name: "Example",
    });
    db.store.attribute_definition.push({
      id: "attribute-firewall",
      organizationId: "org-1",
      key: "firewall",
      label: "Firewall",
      type: "boolean",
      options: null,
      required: false,
      visibility: "visible",
      source: "manual",
      scriptId: null,
      scriptOutputKey: null,
      sortOrder: 0,
      createdAt: now,
      updatedAt: now,
    });
    db.store.device_attribute.push({
      organizationId: "org-1",
      deviceId: "device-1",
      attributeId: "attribute-firewall",
      value: "true",
      updatedByAccountId: null,
      updatedAt: now,
    });
    db.store.webhook_endpoint.push({
      id: "webhook-1",
      organizationId: "org-1",
      url: "https://hooks.example.com/entra",
      secret: "sealed",
      secretPrefix: "whsec_test",
      description: null,
      eventFilters: [ENTRA_COMPLIANCE_WEBHOOK_EVENT],
      enabled: true,
      lastDeliveryAt: null,
      lastDeliveryStatus: null,
      consecutiveFailures: 0,
      createdAt: now,
      updatedAt: now,
    });

    const outcome = await run(
      syncTenantEntraCompliance({
        db,
        organizationId: "org-1",
        authSecret: "test-secret",
        now,
      }),
    );

    expect(outcome).toMatchObject({ status: "ok", reported: 1 });
    const payload = db.store.webhook_delivery[0]!.payload as any;
    const codes = payload.data.compliance.reasons.map((reason: any) => reason.code);

    expect(payload.data.compliance.state).toBe("non-compliant");
    expect(codes).toEqual(
      expect.arrayContaining([
        "rule.disk_space.failed",
        "rule.firewall.ok",
        "rule.required_app.ok",
        "rule.managed.ok",
      ]),
    );
    expect(codes.indexOf("rule.disk_space.failed")).toBeLessThan(codes.indexOf("rule.firewall.ok"));
  });

  it("delays only the failing rule's downgrade and keeps its own clock", async () => {
    const db = makeDb();
    configure(db, "org-1", {
      reportWindowsGraph: true,
      windowsGraphAcknowledged: true,
      rules: [
        { id: "diskSpace", enabled: true, graceMinutes: 60, threshold: 700 },
        { id: "encryption", enabled: true, graceMinutes: 0 },
      ],
    });
    device(db, "org-1", {
      diskTotal: String(1000n * 1024n ** 3n),
      diskUsed: String(600n * 1024n ** 3n),
      bitLockerEnabled: true,
      bitLockerStatus: 0,
    });
    const { graph, patches } = fakeGraph();

    const first = await run(
      syncTenantEntraCompliance({ db, organizationId: "org-1", graph, now }),
    );

    expect(first).toMatchObject({ status: "ok", reported: 1 });
    expect(patches[0]).toMatchObject({ isCompliant: true });
    const journal = db.store.entra_compliance_device[0]!;
    expect(journal.ruleNonCompliantSince).toMatchObject({ diskSpace: now.toISOString() });
    expect(journal.ruleNonCompliantSince.encryption).toBeUndefined();

    const expired = await run(
      syncTenantEntraCompliance({
        db,
        organizationId: "org-1",
        graph,
        now: new Date(now.getTime() + 61 * 60_000),
      }),
    );

    expect(expired).toMatchObject({ reported: 1 });
    expect(patches.at(-1)).toMatchObject({ isCompliant: false });
    expect(db.store.entra_compliance_device[0]!.lastState).toBe("non-compliant");
  });

it("reads requiredProfile evidence from the device's effective policy scope", async () => {
    const db = makeDb();
    configure(db, "org-1", {
      reportWindowsGraph: false,
      rules: [
        { id: "requiredProfile", enabled: true, graceMinutes: 0, target: "mttx.test.profile" },
      ],
    });
    device(db, "org-1");
    db.store.policy.push({
      id: "policy-1",
      organizationId: "org-1",
      name: "Baseline",
      notes: null,
      priority: 0,
      systemKey: null,
      enabled: true,
      createdAt: now,
      updatedAt: now,
    });
    db.store.configuration.push({
      kind: "mttx.test.profile",
      policyId: "policy-1",
      scope: "device",
      data: {},
      hash: "hash-1",
    });
    db.store.device_policy.push({ deviceId: "device-1", policyId: "policy-1", mode: "include" });

    const preview = await run(previewTenantEntraCompliance({ db, organizationId: "org-1", now }));

    expect(preview.devices[0]?.ruleStates).toEqual([
      { id: "requiredProfile", state: "compliant" },
    ]);
    expect(preview.devices[0]?.reasons.map((reason) => reason.code)).toEqual(
      expect.arrayContaining(["rule.required_profile.ok"]),
    );

    db.store.device_policy[0]!.mode = "exclude";
    const excluded = await run(
      previewTenantEntraCompliance({ db, organizationId: "org-1", now }),
    );

    expect(excluded.devices[0]?.reportedState).toBe("non-compliant");
    expect(excluded.devices[0]?.reasons.map((reason) => reason.code)).toEqual(
      expect.arrayContaining(["rule.required_profile.failed"]),
    );
  });

  it("previews the exact rule output and reports not-applicable for another platform", async () => {
    const db = makeDb();
    configure(db, "org-1", {
      platforms: ["windows", "ios"],
      rules: [
        { id: "encryption", enabled: true, graceMinutes: 0 },
        { id: "managed", enabled: true, graceMinutes: 0 },
      ],
    });
    device(db, "org-1");
    device(db, "org-1", {
      id: "device-2",
      name: "Phone",
      proto: "apple",
      osEdition: "iOS",
      serial: "SERIAL-2",
      entraDeviceId: null,
      passcodePresent: true,
    });

    const preview = await run(previewTenantEntraCompliance({ db, organizationId: "org-1", now }));
    const phone = preview.devices.find((item) => item.name === "Phone")!;
    const laptop = preview.devices.find((item) => item.name === "Laptop")!;

    expect(phone.ruleStates).toEqual([
      { id: "encryption", state: "not-applicable" },
      { id: "managed", state: "compliant" },
    ]);
    expect(phone.reasons.map((reason) => reason.code)).toEqual(
      expect.arrayContaining(["rule.encryption.not_applicable"]),
    );
    expect(phone.reportedState).toBe("compliant");
    expect(laptop.ruleStates).toEqual([
      { id: "encryption", state: "compliant" },
      { id: "managed", state: "compliant" },
    ]);

    const single = await run(
      previewTenantEntraCompliance({ db, organizationId: "org-1", now, deviceId: "device-2" }),
    );
    expect(single.devices.map((item) => item.deviceId)).toEqual(["device-2"]);
  });
});

describe("Entra compliance review regressions", () => {
  const webhook = (db: ReturnType<typeof makeDb>, organizationId: string) =>
    db.store.webhook_endpoint.push({
      id: "webhook-1",
      organizationId,
      url: "https://hooks.example.com/entra",
      secret: "sealed",
      secretPrefix: "whsec_test",
      description: null,
      eventFilters: [ENTRA_COMPLIANCE_WEBHOOK_EVENT],
      enabled: true,
      lastDeliveryAt: null,
      lastDeliveryStatus: null,
      consecutiveFailures: 0,
      createdAt: now,
      updatedAt: now,
    });

  it("backfills Graph after a webhook-only report when the ack is turned on", async () => {
    const db = makeDb();
    configure(db, "org-1", { reportWebhook: true, windowsGraphAcknowledged: false });
    device(db, "org-1");
    webhook(db, "org-1");
    const { graph, calls, patches } = fakeGraph();

    const first = await run(
      syncTenantEntraCompliance({
        db,
        organizationId: "org-1",
        graph,
        authSecret: "test-secret",
        now,
      }),
    );

    expect(first).toMatchObject({ status: "ok", reported: 1, failed: 0 });
    expect(calls).toEqual([]);
    expect(db.store.entra_compliance_device[0]!.lastWebhookState).toBe("compliant");
    expect(db.store.entra_compliance_device[0]!.lastGraphState ?? null).toBeNull();

    db.store.entra_compliance_config[0]!.windowsGraphAcknowledged = true;
    const second = await run(
      syncTenantEntraCompliance({
        db,
        organizationId: "org-1",
        graph,
        authSecret: "test-secret",
        now,
      }),
    );

    expect(second).toMatchObject({ status: "ok", changed: 1, reported: 1 });
    expect(calls).toEqual([
      { tenantId: "11111111-1111-1111-1111-111111111111", deviceId: "aad-device-1" },
    ]);
    expect(patches).toEqual([
      {
        tenantId: "11111111-1111-1111-1111-111111111111",
        objectId: "entra-object-1",
        isCompliant: true,
        isManaged: true,
      },
    ]);
    expect(db.store.entra_compliance_device[0]!.lastGraphState).toBe("compliant");
    // The webhook already held this state, so it must not be sent twice.
    expect(db.store.webhook_delivery).toHaveLength(1);
  });

  it("clears a stale Entra compliance value when the device becomes unknown", async () => {
    const db = makeDb();
    configure(db, "org-1");
    device(db, "org-1");
    const { graph, patches } = fakeGraph();

    await run(syncTenantEntraCompliance({ db, organizationId: "org-1", graph, now }));
    db.store.device[0]!.status = undefined;

    const outcome = await run(
      syncTenantEntraCompliance({ db, organizationId: "org-1", graph, now }),
    );

    expect(outcome).toMatchObject({ status: "ok", reported: 1 });
    expect(patches.at(-1)).toMatchObject({ isCompliant: false, isManaged: false });
    expect(db.store.entra_compliance_device[0]!.lastGraphState).toBe("unknown");
  });

  it("keeps a legacy BYOD device compliant when rules were never migrated", async () => {
    const db = makeDb();
    configure(db, "org-1", {
      includeOsPolicy: false,
      rules: null,
      platforms: ["ios"],
      reportWebhook: false,
      reportWindowsGraph: false,
    });
    device(db, "org-1", {
      id: "device-ios",
      name: "Phone",
      proto: "apple",
      osEdition: "iOS",
      serial: "SERIAL-IOS",
      entraDeviceId: null,
    });
    db.store.device_apple.push({
      deviceId: "device-ios",
      enrollmentId: "BYOD-1",
      enrollmentMode: "user",
      awaitingConfiguration: false,
      configured: true,
    });

    const preview = await run(previewTenantEntraCompliance({ db, organizationId: "org-1", now }));
    const phone = preview.devices[0]!;

    expect(phone.reportedState).toBe("compliant");
    expect(phone.ruleStates).toEqual([]);
    expect(phone.reasons.map((reason) => reason.code)).not.toContain("rule.managed.failed");
  });

  it("evaluates only one device for a single-device preview", async () => {
    const deviceReads: number[] = [];
    const db = makeDb({}, defaultTables, (table, rows) => {
      if (table === "device") deviceReads.push(rows.length);
    });
    configure(db, "org-1", {
      rules: [
        { id: "requiredProfile", enabled: true, graceMinutes: 0, target: "mttx.test.profile" },
      ],
    });
    device(db, "org-1");
    device(db, "org-1", { id: "device-2", name: "Other", serial: "SERIAL-2" });

    const preview = await run(
      previewTenantEntraCompliance({ db, organizationId: "org-1", now, deviceId: "device-1" }),
    );

    expect(preview.devices.map((item) => item.deviceId)).toEqual(["device-1"]);
    expect(deviceReads.length).toBeGreaterThan(0);
    expect(Math.max(...deviceReads)).toBe(1);
  });

  it("paginates the fleet preview and reports truncation", async () => {
    const db = makeDb();
    configure(db, "org-1");
    device(db, "org-1", { id: "device-1", name: "A" });
    device(db, "org-1", { id: "device-2", name: "B", serial: "SERIAL-2" });
    device(db, "org-1", { id: "device-3", name: "C", serial: "SERIAL-3" });

    const first = await run(
      previewTenantEntraCompliance({ db, organizationId: "org-1", now, limit: 2 }),
    );
    const second = await run(
      previewTenantEntraCompliance({ db, organizationId: "org-1", now, limit: 2, offset: 2 }),
    );

    expect(first.devices.map((item) => item.name)).toEqual(["A", "B"]);
    expect(first.truncated).toBe(true);
    expect(second.devices.map((item) => item.name)).toEqual(["C"]);
    expect(second.truncated).toBe(false);
  });

  it("audits a reason-only change without a state transition", async () => {
    const db = makeDb();
    configure(db, "org-1", { reportWebhook: true, reportWindowsGraph: false });
    device(db, "org-1");
    webhook(db, "org-1");

    await run(
      syncTenantEntraCompliance({ db, organizationId: "org-1", authSecret: "test-secret", now }),
    );
    // Keep every channel's reported state but change the explanation, as a
    // tenant rule edit would.
    const journal = db.store.entra_compliance_device[0]!;
    journal.lastReasons = [{ code: "rule.old", label: "Old", source: "rule", severity: "info" }];

    const outcome = await run(
      syncTenantEntraCompliance({ db, organizationId: "org-1", authSecret: "test-secret", now }),
    );

    expect(outcome).toMatchObject({ status: "ok", changed: 0, skipped: 1 });
    expect(
      db.store.audit_log.filter((row: any) => row.action === "entra.compliance_reasons_changed"),
    ).toHaveLength(1);
  });

  it("reports a tenant-level sweep error as errored, not disabled", async () => {
    const db = makeDb();
    configure(db, "org-1", {
      rules: [{ id: "from-a-newer-build", enabled: true, graceMinutes: 0 }],
    });
    device(db, "org-1");

    const scheduled = await run(runScheduledEntraCompliance({ db, now, concurrency: 1 }));

    expect(scheduled).toMatchObject({ due: 1, succeeded: 0, errored: 1, disabled: 0 });
  });

  const profilePolicy = (
    db: ReturnType<typeof makeDb>,
    organizationId: string,
    id: string,
    kind: string,
    options: { readonly systemKey?: string | null; readonly scope?: "device" | "user" } = {},
  ) => {
    db.store.policy.push({
      id,
      organizationId,
      name: id,
      notes: null,
      priority: 0,
      systemKey: options.systemKey ?? null,
      enabled: true,
      createdAt: now,
      updatedAt: now,
    });
    db.store.configuration.push({
      kind,
      policyId: id,
      scope: options.scope ?? "device",
      data: {},
      hash: `hash-${id}`,
    });
  };

  it("counts a user-assigned profile as applied in preview and sync", async () => {
    const db = makeDb();
    configure(db, "org-1", {
      reportWebhook: true,
      reportWindowsGraph: false,
      rules: [
        { id: "requiredProfile", enabled: true, graceMinutes: 0, target: "mttx.test.user.profile" },
      ],
    });
    device(db, "org-1");
    webhook(db, "org-1");
    db.store.user.push({
      id: "user-1",
      organizationId: "org-1",
      name: "User",
      email: "user@example.com",
      externalId: null,
      source: "manual",
      disabled: false,
      createdAt: now,
      updatedAt: now,
    });
    db.store.device_user.push({
      organizationId: "org-1",
      deviceId: "device-1",
      userId: "user-1",
      source: "manual",
      createdAt: now,
    });
    profilePolicy(db, "org-1", "policy-user", "mttx.test.user.profile");
    db.store.user_policy.push({
      organizationId: "org-1",
      userId: "user-1",
      policyId: "policy-user",
      mode: "include",
      createdAt: now,
    });

    const preview = await run(previewTenantEntraCompliance({ db, organizationId: "org-1", now }));

    expect(preview.devices[0]?.ruleStates).toEqual([
      { id: "requiredProfile", state: "compliant" },
    ]);

    const outcome = await run(
      syncTenantEntraCompliance({
        db,
        organizationId: "org-1",
        authSecret: "test-secret",
        now,
      }),
    );

    expect(outcome).toMatchObject({ status: "ok", reported: 1 });
    expect(db.store.webhook_delivery[0]!.payload).toMatchObject({
      data: { compliance: { state: "compliant" } },
    });
  });

  it("counts the implicit OS-update policy kind", async () => {
    const db = makeDb();
    configure(db, "org-1", {
      rules: [
        { id: "requiredProfile", enabled: true, graceMinutes: 0, target: "mttx.test.implicit" },
      ],
    });
    device(db, "org-1");
    profilePolicy(db, "org-1", "policy-implicit", "mttx.test.implicit", {
      systemKey: OS_UPDATE_SYSTEM_POLICY_KEY,
    });

    const preview = await run(previewTenantEntraCompliance({ db, organizationId: "org-1", now }));

    expect(preview.devices[0]?.ruleStates).toEqual([
      { id: "requiredProfile", state: "compliant" },
    ]);
  });

  it("ignores a disabled or foreign user's policy assignment", async () => {
    const seed = (input: { readonly disabled: boolean; readonly organizationId: string }) => {
      const db = makeDb();
      configure(db, "org-1", {
        rules: [
          {
            id: "requiredProfile",
            enabled: true,
            graceMinutes: 0,
            target: "mttx.test.denied.profile",
          },
        ],
      });
      device(db, "org-1");
      db.store.user.push({
        id: "user-1",
        organizationId: input.organizationId,
        name: "User",
        email: "user@example.com",
        externalId: null,
        source: "manual",
        disabled: input.disabled,
        createdAt: now,
        updatedAt: now,
      });
      db.store.device_user.push({
        organizationId: "org-1",
        deviceId: "device-1",
        userId: "user-1",
        source: "manual",
        createdAt: now,
      });
      profilePolicy(db, "org-1", "policy-denied", "mttx.test.denied.profile");
      db.store.user_policy.push({
        organizationId: "org-1",
        userId: "user-1",
        policyId: "policy-denied",
        mode: "include",
        createdAt: now,
      });

      return db;
    };

    for (const input of [
      { disabled: true, organizationId: "org-1" },
      { disabled: false, organizationId: "org-2" },
    ]) {
      const preview = await run(
        previewTenantEntraCompliance({ db: seed(input), organizationId: "org-1", now }),
      );

      expect(preview.devices[0]?.ruleStates).toEqual([
        { id: "requiredProfile", state: "non-compliant" },
      ]);
    }
  });

  it("isolates one device's evaluation failure from the rest of the fleet", async () => {
    const db = makeDb();
    configure(db, "org-1", {
      reportWebhook: false,
      reportWindowsGraph: false,
      rules: [{ id: "requiredApp", enabled: true, graceMinutes: 0, target: "com.example.app" }],
    });
    device(db, "org-1", { id: "device-1", name: "Good" });
    device(db, "org-1", { id: "device-2", name: "Bad", serial: "SERIAL-2" });
    db.store.device_application.push({
      organizationId: "org-1",
      deviceId: "device-2",
      bundleId: { toString: () => { throw new Error("broken bundle"); } },
      name: "Broken",
    });

    const preview = await run(
      previewTenantEntraCompliance({ db, organizationId: "org-1", now, limit: 10 }),
    );
    const good = preview.devices.find((item) => item.deviceId === "device-1")!;
    const bad = preview.devices.find((item) => item.deviceId === "device-2")!;

    expect(good.error).toBeNull();
    expect(bad.error).toContain("trim");
    expect(bad.reasons.map((reason) => reason.code)).toContain("capability.evaluation_failed");

    const outcome = await run(
      syncTenantEntraCompliance({
        db,
        organizationId: "org-1",
        now,
      }),
    );

    expect(outcome).toMatchObject({ status: "ok", skipped: 2 });
    expect(
      db.store.audit_log.filter(
        (row: any) => row.action === "entra.compliance_evaluation_failed",
      ),
    ).toHaveLength(1);
  });

  it("matches Windows delivery for user-scoped profile kinds", async () => {
    const db = makeDb();
    configure(db, "org-1", {
      platforms: ["windows", "macos"],
      reportWebhook: true,
      reportWindowsGraph: false,
      rules: [
        {
          id: "requiredProfile",
          enabled: true,
          graceMinutes: 0,
          target: "mttx.test.user.scope",
        },
      ],
    });
    webhook(db, "org-1");
    device(db, "org-1", { id: "device-win", name: "Win" });
    device(db, "org-1", {
      id: "device-win2",
      name: "Win2",
      serial: "SERIAL-W2",
      entraDeviceId: "aad-w2",
    });
    device(db, "org-1", {
      id: "device-mac",
      name: "Mac",
      proto: "apple",
      osEdition: "macOS",
      serial: "SERIAL-MAC",
      entraDeviceId: null,
    });
    profilePolicy(db, "org-1", "policy-user-scope", "mttx.test.user.scope", {
      scope: "user",
    });

    for (const deviceId of ["device-win", "device-mac"])
      db.store.device_policy.push({
        deviceId,
        policyId: "policy-user-scope",
        mode: "include",
      });

    const fleet = await run(
      previewTenantEntraCompliance({ db, organizationId: "org-1", now }),
    );
    const windows = fleet.devices.find((item) => item.deviceId === "device-win")!;
    const otherWindows = fleet.devices.find((item) => item.deviceId === "device-win2")!;
    const mac = fleet.devices.find((item) => item.deviceId === "device-mac")!;

    expect(windows.reportedState).toBe("compliant");
    expect(windows.ruleStates).toEqual([{ id: "requiredProfile", state: "compliant" }]);
    expect(otherWindows.reportedState).toBe("non-compliant");
    // macOS has a per-login channel, so the user-scoped kind is not a device
    // profile there and the rule must not borrow the Windows behaviour.
    expect(mac.reportedState).toBe("non-compliant");

    const single = await run(
      previewTenantEntraCompliance({ db, organizationId: "org-1", now, deviceId: "device-win" }),
    );
    expect(single.devices[0]?.reportedState).toBe("compliant");

    const outcome = await run(
      syncTenantEntraCompliance({
        db,
        organizationId: "org-1",
        authSecret: "test-secret",
        now,
      }),
    );
    expect(outcome).toMatchObject({ status: "ok", reported: 3 });
    const winDelivery = db.store.webhook_delivery.find(
      (delivery: any) => delivery.payload?.data?.device?.id === "device-win",
    );
    const macDelivery = db.store.webhook_delivery.find(
      (delivery: any) => delivery.payload?.data?.device?.id === "device-mac",
    );

    expect(winDelivery?.payload?.data?.compliance?.state).toBe("compliant");
    expect(macDelivery?.payload?.data?.compliance?.state).toBe("non-compliant");
  });
});
