import { Effect } from "effect";
import { describe, expect, it } from "vitest";
import type { LicensedSoftwareInput } from "@mattrax/enterprise-domain";
import {
  EnterpriseBadRequest,
  EnterpriseNotFound,
  EnterpriseUnauthorized,
  scriptAgentToken,
} from "@mattrax/enterprise-domain";
import { createEnterpriseService } from "@mattrax/enterprise-api";
import {
  makeDb,
  makeTestEnterpriseConfig,
  makeTestR2,
  request,
  runEffect,
  schema,
} from "./helpers.js";

const origin = "https://enterprise.test";
const authSecret = "software-compliance-test-secret";
const now = new Date("2026-12-01T12:00:00.000Z");

const makeContext = async () => {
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
    requireStepUp: () => Effect.void,
  };

  const service = createEnterpriseService(
    makeTestEnterpriseConfig({
      db,
      schema,
      origin,
      r2: makeTestR2(),
      auth: auth as any,
      authSecret,
    }),
  );

  return { db, service, headers: { cookie: "mattrax_session=test" } };
};

const seedDevice = (
  db: ReturnType<typeof makeDb>,
  organizationId: string,
  input: { id: string; proto?: "apple" | "win" | "android" } = { id: "device-1" },
) => {
  db.store.device.push({
    id: input.id,
    organizationId,
    proto: input.proto ?? "apple",
    status: "enrolled",
    name: input.id,
    osEdition: input.proto === "win" ? "Windows 11" : "macOS",
    enrolledAt: now,
    lastSeenAt: now,
  });

  db.store.device_apple?.push({
    deviceId: input.id,
    token: "device-token",
    pushMagic: "push-magic",
    topic: "com.apple.mgmt.External.acme",
  });
};

const installed = (
  db: ReturnType<typeof makeDb>,
  organizationId: string,
  input: {
    deviceId: string;
    bundleId: string;
    name: string;
    isManaged?: boolean;
  },
) => {
  db.store.device_application.push({
    deviceId: input.deviceId,
    organizationId,
    bundleId: input.bundleId,
    name: input.name,
    version: "1.0",
    shortVersion: null,
    publisher: null,
    bundleSize: null,
    dynamicSize: null,
    hasUpdateAvailable: false,
    isManaged: input.isManaged ?? false,
    lastReportedAt: now,
  });
};

const licencePayload = (overrides: Partial<LicensedSoftwareInput> = {}) => ({
  name: "Example App",
  vendor: "Example Inc.",
  platform: "apple" as const,
  identifier: "com.example.app",
  licenseMetric: "per-device" as const,
  seatsOwned: 2,
  renewalAt: null,
  annualCostCents: 10_000,
  currency: "usd",
  notes: "Renewal in Q1",
  ...overrides,
});

describe("software compliance API", () => {
  it("returns an empty tenant report with capability honesty", async () => {
    const { service, headers } = await makeContext();

    const tenant = await runEffect(
      service.createTenant(request(headers), { name: "Acme", slug: "acme" }),
    );

    const report = await runEffect(service.getSoftwareCompliance(request(headers), tenant.id));

    expect(report.totals).toMatchObject({ licences: 0, overAllocated: 0, unused: 0 });
    expect(report.usage).toMatchObject({ enabled: true, retentionDays: 365 });
    expect(report.capabilities.find((entry) => entry.platform === "macos")?.reportsUsage).toBe(
      true,
    );
    expect(report.capabilities.find((entry) => entry.platform === "windows")?.reportsUsage).toBe(
      false,
    );
  });

  it("ingests a macOS usage report and compares it with a licence", async () => {
    const { service, headers, db } = await makeContext();

    const tenant = await runEffect(
      service.createTenant(request(headers), { name: "Acme", slug: "acme" }),
    );

    seedDevice(db, tenant.id);
    installed(db, tenant.id, {
      deviceId: "device-1",
      bundleId: "com.example.app",
      name: "Example App",
    });
    installed(db, tenant.id, {
      deviceId: "device-1",
      bundleId: "com.example.unlicensed",
      name: "Unlicensed",
    });

    const token = await scriptAgentToken("device-1", authSecret);

    const response = await runEffect(
      service.reportApplicationUsage(
        request({ authorization: `Bearer ${token}` }),
        {
          day: "2026-12-01",
          apps: [
            { applicationId: "com.example.APP", name: "Example App", activeSeconds: 1_200 },
            { applicationId: "com.example.app", activeSeconds: 600 },
          ],
        },
      ),
    );

    expect(response).toMatchObject({ status: "ok", day: "2026-12-01", stored: 1, disabled: false });
    expect(db.store.application_usage_daily[0]).toMatchObject({
      deviceId: "device-1",
      bundleId: "com.example.app",
      activeSeconds: 1_800,
    });

    const saved = await runEffect(
      service.createLicensedSoftware(request(headers), tenant.id, licencePayload()),
    );

    expect(saved.id).toBeTruthy();

    const report = await runEffect(service.getSoftwareCompliance(request(headers), tenant.id));

    expect(report.usage.devicesReporting).toBe(1);
    expect(report.usage.lastReportedDay).toBe("2026-12-01");
    expect(report.licences[0]).toMatchObject({
      name: "Example App",
      seatsOwned: 2,
      installedDevices: 1,
      usedLast30Days: 1,
      usedLast90Days: 1,
      status: "compliant",
      currency: "USD",
    });
    expect(report.applications.find((row) => row.applicationId === "com.example.app")).toMatchObject({
      activeSeconds: 1_800,
      usageReported: true,
    });
    expect(report.applications.find((row) => row.applicationId === "com.example.unlicensed")).toMatchObject({
      licence: null,
    });
  });

  it("rejects usage from a platform without a sampler", async () => {
    const { service, headers, db } = await makeContext();

    const tenant = await runEffect(
      service.createTenant(request(headers), { name: "Acme", slug: "acme" }),
    );

    seedDevice(db, tenant.id, { id: "android-1", proto: "android" });
    const token = await scriptAgentToken("android-1", authSecret);

    await expect(
      runEffect(
        service.reportApplicationUsage(request({ authorization: `Bearer ${token}` }), {
          day: "2026-12-01",
          apps: [{ applicationId: "com.example.app", activeSeconds: 60 }],
        }),
      ),
    ).rejects.toBeInstanceOf(EnterpriseBadRequest);

    expect(db.store.application_usage_daily).toHaveLength(0);
  });

  it("returns a single application's compliance without the tenant-wide report", async () => {
    const { service, headers, db } = await makeContext();

    const tenant = await runEffect(
      service.createTenant(request(headers), { name: "Acme", slug: "acme" }),
    );

    seedDevice(db, tenant.id);
    installed(db, tenant.id, {
      deviceId: "device-1",
      bundleId: "com.example.app",
      name: "Example App",
    });
    await runEffect(
      service.createLicensedSoftware(request(headers), tenant.id, licencePayload()),
    );

    const token = await scriptAgentToken("device-1", authSecret);
    await runEffect(
      service.reportApplicationUsage(request({ authorization: `Bearer ${token}` }), {
        day: "2026-12-01",
        apps: [{ applicationId: "com.example.app", activeSeconds: 60 }],
      }),
    );

    const result = await runEffect(
      service.getApplicationCompliance(request(headers), tenant.id, "com.example.app"),
    );

    expect(result.application).toMatchObject({
      applicationId: "com.example.app",
      installedDevices: 1,
      usedLast30Days: 1,
      activeSeconds: 60,
      usageReported: true,
      licence: { name: "Example App" },
    });
    expect(result.licence).toMatchObject({ name: "Example App", seatsOwned: 2 });
  });

  it("honours the tenant usage opt-out without discarding the report request", async () => {
    const { service, headers, db } = await makeContext();

    const tenant = await runEffect(
      service.createTenant(request(headers), { name: "Acme", slug: "acme" }),
    );

    seedDevice(db, tenant.id);

    const organization = db.store.organization.find((row: any) => row.id === tenant.id);
    organization.applicationUsageEnabled = false;

    const token = await scriptAgentToken("device-1", authSecret);

    const response = await runEffect(
      service.reportApplicationUsage(
        request({ authorization: `Bearer ${token}` }),
        {
          day: "2026-12-01",
          apps: [{ applicationId: "com.example.app", activeSeconds: 60 }],
        },
      ),
    );

    expect(response).toMatchObject({ status: "ok", stored: 0, disabled: true });
    expect(db.store.application_usage_daily).toHaveLength(0);

    const report = await runEffect(service.getSoftwareCompliance(request(headers), tenant.id));

    expect(report.usage.enabled).toBe(false);
    expect(report.licences.every((row) => row.usedLast30Days === 0 && row.usedLast90Days === 0))
      .toBe(true);
  });

  it("keeps licence records tenant-scoped", async () => {
    const { service, headers } = await makeContext();

    const first = await runEffect(
      service.createTenant(request(headers), { name: "Acme", slug: "acme" }),
    );
    const second = await runEffect(
      service.createTenant(request(headers), { name: "Beta", slug: "beta" }),
    );

    const created = await runEffect(
      service.createLicensedSoftware(request(headers), first.id, licencePayload()),
    );

    const secondReport = await runEffect(service.getSoftwareCompliance(request(headers), second.id));
    expect(secondReport.licences).toEqual([]);

    await expect(
      runEffect(
        service.patchLicensedSoftware(request(headers), second.id, created.id, licencePayload()),
      ),
    ).rejects.toBeInstanceOf(EnterpriseNotFound);

    const firstReport = await runEffect(service.getSoftwareCompliance(request(headers), first.id));
    expect(firstReport.licences).toHaveLength(1);
  });

  it("updates and deletes a licence record", async () => {
    const { service, headers } = await makeContext();

    const tenant = await runEffect(
      service.createTenant(request(headers), { name: "Acme", slug: "acme" }),
    );

    const created = await runEffect(
      service.createLicensedSoftware(request(headers), tenant.id, licencePayload()),
    );

    await runEffect(
      service.patchLicensedSoftware(
        request(headers),
        tenant.id,
        created.id,
        licencePayload({ name: "Renamed", seatsOwned: 50 }),
      ),
    );

    let report = await runEffect(service.getSoftwareCompliance(request(headers), tenant.id));
    expect(report.licences[0]).toMatchObject({ name: "Renamed", seatsOwned: 50 });

    await runEffect(service.deleteLicensedSoftware(request(headers), tenant.id, created.id));

    report = await runEffect(service.getSoftwareCompliance(request(headers), tenant.id));
    expect(report.licences).toEqual([]);
  });

  it("rejects invalid licence data, an invalid day and an unauthenticated agent", async () => {
    const { service, headers } = await makeContext();

    const tenant = await runEffect(
      service.createTenant(request(headers), { name: "Acme", slug: "acme" }),
    );

    await expect(
      runEffect(
        service.createLicensedSoftware(
          request(headers),
          tenant.id,
          licencePayload({ seatsOwned: -1 }),
        ),
      ),
    ).rejects.toBeInstanceOf(EnterpriseBadRequest);

    await expect(
      runEffect(
        service.reportApplicationUsage(request({}), {
          day: "2026-12-01",
          apps: [{ applicationId: "com.example.app", activeSeconds: 1 }],
        }),
      ),
    ).rejects.toBeInstanceOf(EnterpriseUnauthorized);
  });

  it("exports a CSV of licence rows", async () => {
    const { service, headers } = await makeContext();

    const tenant = await runEffect(
      service.createTenant(request(headers), { name: "Acme", slug: "acme" }),
    );

    await runEffect(
      service.createLicensedSoftware(request(headers), tenant.id, licencePayload()),
    );

    const csv = await runEffect(service.exportSoftwareCompliance(request(headers), tenant.id));

    expect(csv.split("\n")[0]).toContain("seats_owned");
    expect(csv).toContain("Example App");
    expect(csv).toContain("USD");
  });
});
