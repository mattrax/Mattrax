import { describe, expect, it } from "vitest";
import { Effect } from "effect";
import { createEnterpriseService } from "@mattrax/enterprise-api";
import {
  makeDb,
  makeTestEnterpriseConfig,
  makeTestR2,
  request,
  runEffect,
  schema,
} from "./helpers.js";

const now = new Date("2026-12-01T12:00:00.000Z");
const orgId = "org-1";

const user = {
  id: "user-1",
  name: "Owner",
  email: "owner@example.com",
  emailVerified: true,
  image: null,
  createdAt: now,
  updatedAt: now,
};

const organization = {
  id: orgId,
  name: "Acme",
  slug: "acme",
  requireMfa: false,
  scriptsEnabled: true,
  appStoreRegion: "US",
  createdAt: now,
  updatedAt: now,
};

const application = {
  id: "app-1",
  organizationId: orgId,
  name: "Google Chrome",
  platform: "apple",
  bundleId: "com.google.Chrome",
  version: "120.0",
  source: "store",
  manifestUrl: null,
  storeId: "123456",
  fileName: null,
  contentType: null,
  size: null,
  sha256: null,
  r2Key: null,
  notes: null,
  catalogueTitleId: null,
  catalogueMethodId: null,
  catalogueTarget: "macos",
  catalogueKind: "apple-app-store",
  availability: "available",
  availabilityReason: null,
  lastSeenAt: now,
  removeOnUnassign: false,
  createdAt: now,
  updatedAt: now,
};

const installer = {
  id: "installer-1",
  organizationId: orgId,
  applicationId: "app-1",
  platform: "apple",
  source: "store",
  bundleId: "com.google.Chrome",
  version: "121.0",
  manifestUrl: null,
  storeId: "123456",
  fileName: null,
  contentType: null,
  size: null,
  sha256: null,
  r2Key: null,
  minOsVersion: null,
  requiredCapability: null,
  priority: 1,
  provisioningExpiresAt: null,
  createdAt: now,
  updatedAt: now,
};

const device = {
  id: "device-1",
  organizationId: orgId,
  proto: "apple",
  status: "enrolled",
  name: "Mac One",
  osEdition: "macOS",
  osVersion: "14.1",
  capabilities: [],
  lastSeenAt: now,
  enrolledAt: now,
  inventoryUpdatedAt: now,
};

const policy = {
  id: "policy-1",
  organizationId: orgId,
  applicationId: "app-1",
  name: "Chrome 121",
  platform: "apple",
  minimumVersion: "120.0",
  targetVersion: "121.0",
  allowDowngrade: false,
  patchUnknown: false,
  delivery: "automatic",
  action: "enforce",
  deferralDays: 0,
  deadlineDays: 7,
  retryLimit: 2,
  enabled: true,
  priority: 0,
  createdByAccountId: null,
  createdAt: now,
  updatedAt: now,
};

const assignment = {
  patchPolicyId: "policy-1",
  organizationId: orgId,
  targetType: "device",
  targetId: "device-1",
  mode: "include",
  createdAt: now,
};

const inventory = {
  deviceId: "device-1",
  organizationId: orgId,
  bundleId: "com.google.Chrome",
  name: "Google Chrome",
  version: "119.0",
  shortVersion: null,
  publisher: null,
  bundleSize: null,
  dynamicSize: null,
  hasUpdateAvailable: false,
  isManaged: true,
  lastReportedAt: now,
};

const setup = (
  options: {
    readonly role?: string;
    readonly customRole?: Array<string>;
    readonly policyOverrides?: Partial<typeof schema.patchPolicy.$inferInsert>;
    readonly withDeviceAssignment?: boolean;
  } = {},
) => {
  const db = makeDb({
    account: [user],
    organization: [organization],
    member: [
      {
        id: "member-1",
        organizationId: orgId,
        accountId: user.id,
        role: options.role ?? "owner",
        customRoleId: options.customRole ? "role-1" : null,
        createdAt: now,
        updatedAt: now,
      },
    ],
    ...(options.customRole
      ? {
          tenant_role: [
            {
              id: "role-1",
              organizationId: orgId,
              name: "Dashboard only",
              permissions: options.customRole,
              createdAt: now,
              updatedAt: now,
            },
          ],
        }
      : {}),
    application: [application],
    application_installer: [installer],
    application_device:
      options.withDeviceAssignment === false
        ? []
        : [{ deviceId: "device-1", applicationId: "app-1" }],
    device: [device],
    device_application: [inventory],
    patch_policy: [{ ...policy, ...options.policyOverrides }],
    patch_policy_assignment: options.withDeviceAssignment === false ? [] : [assignment],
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
      authSecret: "patch-policy-test-secret",
    }),
  );

  return { db, service, headers: { cookie: "mattrax_session=test" } };
};

describe("patch policy HTTP handlers", () => {
  it("lists and reads a policy with compliance", async () => {
    const { service, headers } = setup();

    const list = await runEffect(service.listPatchPolicies(request(headers), orgId));
    expect(list.policies).toHaveLength(1);
    expect(list.policies[0]?.counts.belowMinimum).toBe(1);

    const detail = await runEffect(service.getPatchPolicy(request(headers), orgId, "policy-1"));
    expect(detail.devices).toMatchObject([
      { deviceId: "device-1", state: "below-minimum", reportedVersion: "119.0" },
    ]);
  });

  it("creates, edits and deletes a policy with audit", async () => {
    const { db, service, headers } = setup();

    const created = await runEffect(
      service.createPatchPolicy(request(headers), orgId, {
        name: "Chrome 122",
        applicationId: "app-1",
        targetVersion: "122.0",
        action: "defer",
        assignments: [{ targetType: "device", targetId: "device-1" }],
      }),
    );

    expect(created.id).toMatch(/^pp_/);
    expect(db.store.patch_policy).toHaveLength(2);
    expect(db.store.audit_log?.some((row) => row.action === "patch_policy.created")).toBe(true);

    await runEffect(
      service.patchPatchPolicy(request(headers), orgId, created.id, { name: "Renamed" }),
    );
    expect(db.store.audit_log?.some((row) => row.action === "patch_policy.updated")).toBe(true);

    await runEffect(service.deletePatchPolicy(request(headers), orgId, created.id));
    expect(db.store.patch_policy).toHaveLength(1);
  });

  it("queues the update through the existing install path and is idempotent", async () => {
    const { db, service, headers } = setup();

    const result = await runEffect(
      service.queuePatchPolicyUpdates(request(headers), orgId, "policy-1", {}),
    );

    expect(result).toMatchObject({ status: "ok", queued: 1, dryRun: false });
    expect(db.store.device_command).toHaveLength(1);
    expect(db.store.device_command[0]).toMatchObject({ requestType: "InstallApplication" });
    expect(db.store.application_install).toHaveLength(1);
    expect(db.store.patch_update[0]).toMatchObject({ status: "queued", attemptCount: 1 });
    expect(db.store.audit_log?.some((row) => row.action === "patch_policy.updates_queued")).toBe(
      true,
    );

    const second = await runEffect(
      service.queuePatchPolicyUpdates(request(headers), orgId, "policy-1", {}),
    );

    expect(second.queued).toBe(0);
    expect(db.store.device_command).toHaveLength(1);
    expect(db.store.patch_update).toHaveLength(1);
  });

  it("does not send a command for notify or a dry run", async () => {
    const notify = setup({ policyOverrides: { action: "notify" } });

    await runEffect(
      notify.service.queuePatchPolicyUpdates(request(notify.headers), orgId, "policy-1", {}),
    );

    expect(notify.db.store.device_command).toHaveLength(0);
    expect(notify.db.store.patch_update[0]).toMatchObject({ status: "notified" });

    const dryRun = setup();
    const result = await runEffect(
      dryRun.service.queuePatchPolicyUpdates(request(dryRun.headers), orgId, "policy-1", {
        dryRun: true,
      }),
    );

    expect(result).toMatchObject({ queued: 1, dryRun: true });
    expect(dryRun.db.store.device_command).toHaveLength(0);
    expect(dryRun.db.store.patch_update).toHaveLength(0);
  });

  it("rejects an unreachable target instead of promising the update", async () => {
    const { service, headers } = setup({ policyOverrides: { targetVersion: "130.0" } });

    await expect(
      runEffect(service.queuePatchPolicyUpdates(request(headers), orgId, "policy-1", {})),
    ).rejects.toThrow(/newest catalogue installer/);
  });

  it("requires applications.write", async () => {
    const { service, headers } = setup({ role: "viewer" });

    await expect(
      runEffect(
        service.createPatchPolicy(request(headers), orgId, {
          name: "Chrome",
          applicationId: "app-1",
          targetVersion: "121.0",
        }),
      ),
    ).rejects.toThrow();
  });

  it("gates the dashboard patch dataset on applications.read", async () => {
    const { service, headers } = setup({ customRole: ["dashboards.read"] });

    await expect(
      runEffect(
        service.queryDashboardBatch(request(headers), orgId, {
          queries: [{ dataset: "patch", query: { all: [] } }],
        }),
      ),
    ).rejects.toThrow(/applications.read/);
  });

  it("reports per-device patch status", async () => {
    const { service, headers } = setup();

    const status = await runEffect(
      service.getDevicePatchStatus(request(headers), orgId, "device-1"),
    );

    expect(status).toMatchObject({
      deviceId: "device-1",
      policies: [{ policyId: "policy-1", state: "below-minimum" }],
    });
  });
});
