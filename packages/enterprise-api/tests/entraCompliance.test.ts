import { Effect } from "effect";
import { describe, expect, it } from "vitest";
import {
  EnterpriseBadRequest,
  EnterprisePermissionDenied,
  EnterpriseUnauthorized,
  StepUpRequired,
} from "@mattrax/enterprise-domain";
import { permissionForMethod } from "@mattrax/enterprise-identity";
import { createEnterpriseService } from "@mattrax/enterprise-api";
import {
  makeDb,
  request,
  runEffect,
  schema,
  makeTestR2,
  makeTestEnterpriseConfig,
} from "./helpers.js";

const origin = "https://enterprise.test";

const authSecret = "enterprise-test-secret";

const now = new Date("2026-11-20T12:00:00.000Z");

const makeContext = async (options: { readonly stepUpError?: boolean } = {}) => {
  const db = makeDb();

  db.store.account.push({
    id: "user-1",
    name: "Owner",
    email: "owner@example.com",
    emailVerified: true,
    image: null,
    createdAt: now,
    updatedAt: now,
  });

  const auth = {
    requireUser: (input: any) => {
      const headers = input instanceof Request ? Object.fromEntries(input.headers) : input.headers;

      return headers.cookie
        ? Effect.succeed({ user: db.store.account[0], apiToken: undefined })
        : Effect.fail(new EnterpriseUnauthorized({ message: "Unauthenticated" }));
    },
    listApiTokens: () => Effect.succeed({ tokens: [] }),
    createApiToken: () => Effect.die("not used"),
    revokeApiToken: () => Effect.succeed({ status: "ok" }),
    requestEmailChange: () => Effect.succeed({ status: "ok" }),
    verifyEmailChange: () => Effect.succeed({ status: "ok" }),
    requireStepUp: () =>
      options.stepUpError
        ? Effect.fail(
            new StepUpRequired({
              message: "Step up is required.",
              action: "sso-policy",
              methods: [],
            }),
          )
        : Effect.void,
  };

  const service = createEnterpriseService(
    makeTestEnterpriseConfig({
      db,
      schema,
      origin,
      // SAFETY: these tests never reach R2; the service only stores the binding.
      r2: makeTestR2(),
      // SAFETY: the fake implements the auth methods these tests exercise.
      auth: auth as any,
      authSecret,
    }),
  );

  return { db, service, headers: { cookie: "mattrax_session=test" } };
};

const seedDevice = (db: ReturnType<typeof makeDb>, organizationId: string, id: string) =>
  db.store.device.push({
    id,
    organizationId,
    proto: "win",
    status: "enrolled",
    name: id,
    model: "Surface",
    serial: `SERIAL-${id}`,
    osVersion: "11.0",
    bitLockerEnabled: true,
    bitLockerStatus: 0,
    tpmVersion: "2.0",
    secureBootState: 1,
    domainName: "corp.example",
    entraDeviceId: `aad-${id}`,
    enrolledAt: now,
    lastSeenAt: new Date(),
  });

describe("Entra compliance API", () => {
  it("returns an inert default configuration and capability honesty", async () => {
    const { service, headers } = await makeContext();
    const tenant = await runEffect(
      service.createTenant(request(headers), { name: "Acme", slug: "acme" }),
    );

    const status = await runEffect(service.getEntraCompliance(request(headers), tenant.id));

    expect(status).toMatchObject({
      graphConfigured: false,
      entraLinked: false,
      enabled: false,
      includeOsPolicy: true,
      reportWebhook: true,
      reportWindowsGraph: true,
      windowsGraphAcknowledged: false,
    });
    expect(status.rules.map((rule) => rule.id)).toEqual(["osMinimum"]);
    expect(status.truncated).toBe(false);
    expect(status.capabilities).toEqual(
      expect.arrayContaining([
        expect.objectContaining({ platform: "windows", directGraph: true }),
        expect.objectContaining({ platform: "macos", partnerRequired: true }),
      ]),
    );
  });

  it("saves a configuration and scopes it to the tenant", async () => {
    const { service, headers } = await makeContext();
    const first = await runEffect(
      service.createTenant(request(headers), { name: "Acme", slug: "acme" }),
    );
    const second = await runEffect(
      service.createTenant(request(headers), { name: "Other", slug: "other" }),
    );

    const saved = await runEffect(
      service.patchEntraCompliance(request(headers), first.id, {
        enabled: true,
        platforms: ["windows"],
        compliantHealthLevels: ["healthy", "attention"],
        gracePeriodMinutes: 15,
        syncIntervalMinutes: 30,
      }),
    );

    expect(saved).toMatchObject({
      enabled: true,
      platforms: ["windows"],
      compliantHealthLevels: ["healthy", "attention"],
      gracePeriodMinutes: 15,
      syncIntervalMinutes: 30,
    });
    expect(saved.nextSyncAt).toBeTruthy();

    const other = await runEffect(service.getEntraCompliance(request(headers), second.id));
    expect(other).toMatchObject({ enabled: false });
    expect(other.platforms).toEqual(expect.arrayContaining(["macos", "windows", "android"]));
  });

  it("previews only this tenant's devices", async () => {
    const { db, service, headers } = await makeContext();
    const first = await runEffect(
      service.createTenant(request(headers), { name: "Acme", slug: "acme" }),
    );
    const second = await runEffect(
      service.createTenant(request(headers), { name: "Other", slug: "other" }),
    );

    seedDevice(db, first.id, "device-1");
    seedDevice(db, second.id, "device-2");

    const preview = await runEffect(service.previewEntraCompliance(request(headers), first.id));

    expect(preview.devices.map((item) => item.deviceId)).toEqual(["device-1"]);
  });

  it("validates rule ids, duplicates and per-rule ranges", async () => {
    const { service, headers } = await makeContext();
    const tenant = await runEffect(
      service.createTenant(request(headers), { name: "Acme", slug: "acme" }),
    );

    for (const rules of [
      [{ id: "not-a-rule", enabled: true, graceMinutes: 0 }],
      [
        { id: "managed", enabled: true, graceMinutes: 0 },
        { id: "managed", enabled: true, graceMinutes: 0 },
      ],
      [{ id: "managed", enabled: true, graceMinutes: -1 }],
      [{ id: "staleCheckIn", enabled: true, graceMinutes: 0, threshold: 0 }],
      [{ id: "diskSpace", enabled: true, graceMinutes: 0, threshold: 0 }],
      [{ id: "requiredApp", enabled: true, graceMinutes: 0 }],
    ])
      await expect(
        runEffect(
          service.patchEntraCompliance(request(headers), tenant.id, { rules } as any),
        ),
      ).rejects.toBeInstanceOf(EnterpriseBadRequest);

    const saved = await runEffect(
      service.patchEntraCompliance(request(headers), tenant.id, {
        rules: [
          { id: "diskSpace", enabled: true, graceMinutes: 30, threshold: 15 },
          { id: "osMinimum", enabled: false, graceMinutes: 0 },
        ],
        windowsGraphAcknowledged: true,
      }),
    );

    expect(saved.rules[0]).toMatchObject({ id: "diskSpace", threshold: 15, graceMinutes: 30 });
    expect(saved.includeOsPolicy).toBe(false);
    expect(saved.windowsGraphAcknowledged).toBe(true);
  });

it("rejects fractional or negative preview pagination", async () => {
    const { service, headers } = await makeContext();
    const tenant = await runEffect(
      service.createTenant(request(headers), { name: "Acme", slug: "acme" }),
    );

    for (const query of [
      { limit: 1.5 },
      { offset: -1 },
      { limit: Number.NaN },
    ]) {
      await expect(
        runEffect(service.previewEntraCompliance(request(headers), tenant.id, query as any)),
      ).rejects.toBeInstanceOf(EnterpriseBadRequest);
    }

    const valid = await runEffect(
      service.previewEntraCompliance(request(headers), tenant.id, { limit: 10, offset: 0 }),
    );

    expect(valid.devices).toEqual([]);
  });

  it("previews ordered rule output for one device", async () => {
    const { db, service, headers } = await makeContext();
    const tenant = await runEffect(
      service.createTenant(request(headers), { name: "Acme", slug: "acme" }),
    );

    seedDevice(db, tenant.id, "device-1");
    await runEffect(
      service.patchEntraCompliance(request(headers), tenant.id, {
        enabled: true,
        platforms: ["windows"],
        rules: [
          { id: "encryption", enabled: true, graceMinutes: 0 },
          { id: "managed", enabled: true, graceMinutes: 0 },
        ],
      }),
    );

    const preview = await runEffect(
      service.previewEntraCompliance(request(headers), tenant.id, { deviceId: "device-1" }),
    );

    expect(preview.devices.map((item) => item.deviceId)).toEqual(["device-1"]);
    expect(preview.devices[0]?.ruleStates).toEqual([
      { id: "encryption", state: "compliant" },
      { id: "managed", state: "compliant" },
    ]);
    expect(preview.devices[0]?.reasons.map((reason) => reason.code)).toEqual(
      expect.arrayContaining(["rule.encryption.ok", "rule.managed.ok"]),
    );
  });

it("declares step-up on sync and maps a missing grant to StepUpRequired", async () => {
    const { service, headers } = await makeContext({ stepUpError: true });
    const tenant = await runEffect(
      service.createTenant(request(headers), { name: "Acme", slug: "acme" }),
    );

    await expect(
      runEffect(service.syncEntraCompliance(request(headers), tenant.id)),
    ).rejects.toMatchObject({ _tag: "StepUpRequired", action: "sso-policy" });
  });

  it("audits the acknowledgment transition with its previous value", async () => {
    const { db, service, headers } = await makeContext();
    const tenant = await runEffect(
      service.createTenant(request(headers), { name: "Acme", slug: "acme" }),
    );

    await runEffect(
      service.patchEntraCompliance(request(headers), tenant.id, {
        windowsGraphAcknowledged: true,
      }),
    );

    const audit = db.store.audit_log.find(
      (row: any) =>
        row.organizationId === tenant.id && row.action === "entra.compliance_updated",
    );

    expect(audit?.metadata).toMatchObject({
      windowsGraphAcknowledged: true,
      previousWindowsGraphAcknowledged: false,
    });
  });

  it("rejects an invalid grace period", async () => {
    const { service, headers } = await makeContext();
    const tenant = await runEffect(
      service.createTenant(request(headers), { name: "Acme", slug: "acme" }),
    );

    await expect(
      runEffect(
        service.patchEntraCompliance(request(headers), tenant.id, {
          gracePeriodMinutes: -1,
        }),
      ),
    ).rejects.toBeInstanceOf(EnterpriseBadRequest);
  });

  it("denies writes to a read-only member but allows reads", async () => {
    const { db, service, headers } = await makeContext();
    const tenant = await runEffect(
      service.createTenant(request(headers), { name: "Acme", slug: "acme" }),
    );
    const membership = db.store.member.find(
      (row: any) => row.organizationId === tenant.id && row.accountId === "user-1",
    )!;
    membership.role = "member";

    await expect(
      runEffect(service.patchEntraCompliance(request(headers), tenant.id, { enabled: true })),
    ).rejects.toBeInstanceOf(EnterprisePermissionDenied);

    await expect(
      runEffect(service.getEntraCompliance(request(headers), tenant.id)),
    ).resolves.toBeTruthy();
  });

  it("refuses to sync while reporting is disabled", async () => {
    const { service, headers } = await makeContext();
    const tenant = await runEffect(
      service.createTenant(request(headers), { name: "Acme", slug: "acme" }),
    );

    await expect(
      runEffect(service.syncEntraCompliance(request(headers), tenant.id)),
    ).rejects.toBeInstanceOf(EnterpriseBadRequest);
  });

  it("maps the endpoints to identity read/write permissions", () => {
    expect(permissionForMethod("getEntraCompliance")).toBe("identity.read");
    expect(permissionForMethod("previewEntraCompliance")).toBe("identity.read");
    expect(permissionForMethod("patchEntraCompliance")).toBe("identity.write");
    expect(permissionForMethod("syncEntraCompliance")).toBe("identity.write");
  });
});
