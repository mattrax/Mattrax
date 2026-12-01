import { describe, expect, it } from "vitest";
import { Effect } from "effect";
import { HttpClient } from "effect/http";
import { makeApnsService } from "@mattrax/apns";
import {
  BUILT_IN_ROLE_PERMISSIONS,
  EnterpriseUnauthorized,
  hasPermission,
  PERMISSIONS,
} from "@mattrax/enterprise-domain";
import { createEnterpriseService } from "@mattrax/enterprise-api";
import { permissionForMethod, RequiredPermission } from "@mattrax/enterprise-identity";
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
const otherOrgId = "org-2";
const authSecret = "self-service-handler-secret";

const httpClient = HttpClient.make(() => Effect.die(new Error("unexpected HTTP request in test")));

const owner = {
  id: "account-owner",
  name: "Owner",
  email: "owner@example.com",
  emailVerified: true,
  image: null,
  createdAt: now,
  updatedAt: now,
};

const member = {
  id: "account-member",
  name: "Member",
  email: "member@example.com",
  emailVerified: true,
  image: null,
  createdAt: now,
  updatedAt: now,
};

const outsider = {
  id: "account-outsider",
  name: "Outsider",
  email: "outsider@example.com",
  emailVerified: true,
  image: null,
  createdAt: now,
  updatedAt: now,
};

const organization = {
  id: orgId,
  name: "Acme",
  slug: "acme",
  scriptsEnabled: true,
  selfServiceEnabled: true,
  selfServiceIntro: "Self serve",
  selfServiceSupportUrl: "https://help.example.test",
  selfServiceLinks: [{ id: "help", label: "Help", url: "https://help.example.test" }],
  requireMfa: false,
  createdAt: now,
  updatedAt: now,
};

const otherOrganization = {
  ...organization,
  id: otherOrgId,
  name: "Other",
  slug: "other",
};

type WinAppOverrides = Partial<{
  id: string;
  name: string;
  organizationId: string;
  selfService: boolean;
}>;

const winApp = (id: string, overrides: WinAppOverrides = {}) => ({
  id,
  organizationId: orgId,
  name: "Chrome",
  platform: "win",
  bundleId: "8A69D345-D564-463C-AFF1-A69D9E530F96",
  version: "120.0",
  source: "manifest",
  manifestUrl: "https://cdn.example.test/chrome.msi",
  fileName: "chrome.msi",
  sha256: "c".repeat(64),
  availability: "available",
  selfService: true,
  selfServiceCategory: "Browsers",
  removeOnUnassign: false,
  createdAt: now,
  updatedAt: now,
  ...overrides,
});

const seed = (options: { enabled?: boolean; selfService?: boolean } = {}) => {
  const db = makeDb({
    account: [owner, member, outsider],
    organization: [
      { ...organization, selfServiceEnabled: options.enabled ?? true },
      otherOrganization,
    ],
    member: [
      {
        id: "member-owner",
        organizationId: orgId,
        accountId: owner.id,
        role: "owner",
        customRoleId: null,
        createdAt: now,
        updatedAt: now,
      },
      {
        id: "member-member",
        organizationId: orgId,
        accountId: member.id,
        role: "member",
        customRoleId: null,
        createdAt: now,
        updatedAt: now,
      },
      {
        id: "member-other",
        organizationId: otherOrgId,
        accountId: outsider.id,
        role: "owner",
        customRoleId: null,
        createdAt: now,
        updatedAt: now,
      },
    ],
    // Directory people are separate rows from accounts; the email is the link.
    user: [
      {
        id: "directory-member",
        organizationId: orgId,
        name: "Member",
        email: member.email,
        source: "manual",
        disabled: false,
        createdAt: now,
        updatedAt: now,
      },
      {
        id: "directory-owner",
        organizationId: orgId,
        name: "Owner",
        email: owner.email,
        source: "manual",
        disabled: false,
        createdAt: now,
        updatedAt: now,
      },
    ],
    device: [
      {
        id: "device-member",
        organizationId: orgId,
        proto: "win",
        status: "enrolled",
        name: "Member PC",
        enrolledAt: now,
        lastSeenAt: now,
      },
      {
        id: "device-owner",
        organizationId: orgId,
        proto: "win",
        status: "enrolled",
        name: "Owner PC",
        enrolledAt: now,
        lastSeenAt: now,
      },
      {
        id: "device-other",
        organizationId: otherOrgId,
        proto: "win",
        status: "enrolled",
        name: "Other PC",
        enrolledAt: now,
        lastSeenAt: now,
      },
    ],
    device_user: [
      {
        organizationId: orgId,
        deviceId: "device-member",
        userId: "directory-member",
        source: "manual",
        createdAt: now,
      },
      {
        organizationId: orgId,
        deviceId: "device-owner",
        userId: "directory-owner",
        source: "manual",
        createdAt: now,
      },
    ],
    application: [
      winApp("app-1", {
        selfService: options.selfService ?? true,
      }),
      winApp("app-2", {
        id: "app-2",
        name: "Hidden",
        selfService: false,
      }),
      winApp("app-other", {
        organizationId: otherOrgId,
        name: "Other app",
      }),
    ],
    application_device: [
      { deviceId: "device-member", applicationId: "app-1" },
      { deviceId: "device-member", applicationId: "app-2" },
      { deviceId: "device-other", applicationId: "app-other" },
    ],
    script: [
      {
        id: "script-1",
        organizationId: orgId,
        name: "Repair Wi-Fi",
        description: "Resets the adapter",
        language: "pwsh",
        body: "Restart-Service WlanSvc",
        runAs: "root",
        timeoutSeconds: 300,
        environment: [],
        triggerType: "manual",
        intervalSeconds: null,
        cronExpression: null,
        enabled: true,
        selfService: true,
        selfServiceCategory: "Repairs",
        createdByAccountId: owner.id,
        createdAt: now,
        updatedAt: now,
      },
    ],
    script_assignment: [
      {
        scriptId: "script-1",
        organizationId: orgId,
        targetType: "device",
        targetId: "device-member",
        createdAt: now,
      },
    ],
  });

  const auth = {
    requireUser: (incoming: Request | { headers?: Headers }) => {
      const headers = new Headers(
        // SAFETY: tests pass either The Request from the helper or an Effect
        // wrapper with a headers bag; both expose Headers-compatible entries.
        (incoming as Request).headers,
      );
      const session = headers.get("cookie") ?? "";

      if (session.includes("anonymous"))
        return Effect.fail(new EnterpriseUnauthorized({ message: "Sign in first" }));

      return Effect.succeed({
        user: session.includes("member") ? member : session.includes("outsider") ? outsider : owner,
        apiToken: undefined,
      });
    },
    requireStepUp: () => Effect.void,
    listApiTokens: () => Effect.succeed({ tokens: [] }),
    createApiToken: () => Effect.die("not used"),
    revokeApiToken: () => Effect.succeed({ status: "ok" }),
    requestEmailChange: () => Effect.succeed({ status: "ok" }),
    verifyEmailChange: () => Effect.succeed({ status: "ok" }),
  };

  const apns = makeApnsService({
    name: "fake",
    available: true,
    push: () => Effect.void,
  });

  const service = createEnterpriseService(
    makeTestEnterpriseConfig({
      db,
      schema,
      origin: "https://enterprise.test",
      r2: makeTestR2(),
      auth: auth as never,
      authSecret,
      apns,
    }),
  );

  return { db, service };
};

const asMember = { cookie: "mattrax_session=member" };
const asOwner = { cookie: "mattrax_session=owner" };
const asOutsider = { cookie: "mattrax_session=outsider" };

const runAs = <A, E>(
  permission: "self_service.read" | "self_service.use" | "self_service.write",
  method: string,
  effect: Effect.Effect<A, E, never>,
) =>
  runEffect(
    effect.pipe(
      Effect.provideService(RequiredPermission, { permission, method }),
      Effect.provideService(HttpClient.HttpClient, httpClient),
    ),
  );

describe("self-service permissions", () => {
  it("gives members the portal and action permissions without admin writes", () => {
    expect(PERMISSIONS).toContain("self_service.read");
    expect(PERMISSIONS).toContain("self_service.use");
    expect(PERMISSIONS).toContain("self_service.write");
    expect(hasPermission(BUILT_IN_ROLE_PERMISSIONS.member, "self_service.read")).toBe(true);
    expect(hasPermission(BUILT_IN_ROLE_PERMISSIONS.member, "self_service.use")).toBe(true);
    expect(hasPermission(BUILT_IN_ROLE_PERMISSIONS.member, "self_service.write")).toBe(false);
    expect(hasPermission(BUILT_IN_ROLE_PERMISSIONS.admin, "self_service.write")).toBe(true);
    expect(hasPermission(BUILT_IN_ROLE_PERMISSIONS.auditor, "self_service.use")).toBe(false);
  });

  it("refuses signed-out callers and members who try to configure the portal", async () => {
    const { service } = seed();

    await expect(
      runAs(
        "self_service.read",
        "getSelfServicePortal",
        service.getSelfServicePortal(request({ cookie: "mattrax_session=anonymous" }), orgId),
      ),
    ).rejects.toMatchObject({ _tag: "EnterpriseUnauthorized" });

    await expect(
      runAs(
        "self_service.write",
        "getSelfServiceAdmin",
        service.getSelfServiceAdmin(request(asMember), orgId),
      ),
    ).rejects.toMatchObject({ _tag: "EnterprisePermissionDenied" });
  });

  it("maps every self-service endpoint to its permission", () => {
    expect(permissionForMethod("getSelfServicePortal")).toBe("self_service.read");
    expect(permissionForMethod("getSelfServiceAdmin")).toBe("self_service.write");
    expect(permissionForMethod("patchSelfServiceSettings")).toBe("self_service.write");
    expect(permissionForMethod("patchSelfServiceApplication")).toBe("self_service.write");
    expect(permissionForMethod("patchSelfServiceScript")).toBe("self_service.write");
    expect(permissionForMethod("installSelfServiceApplication")).toBe("self_service.use");
    expect(permissionForMethod("runSelfServiceScript")).toBe("self_service.use");
  });
});

describe("self-service portal", () => {
  it("only shows published items assigned to the caller's linked device", async () => {
    const { service } = seed();

    const portal = await runAs(
      "self_service.read",
      "getSelfServicePortal",
      service.getSelfServicePortal(request(asMember), orgId),
    );

    expect(portal.enabled).toBe(true);
    expect(portal.devices.map((device) => device.id)).toEqual(["device-member"]);
    expect(portal.applications.map((app) => app.name)).toEqual(["Chrome"]);
    expect(portal.applications[0]).toMatchObject({
      category: "Browsers",
      eligibleDeviceIds: ["device-member"],
    });
    expect(portal.scripts.map((script) => script.name)).toEqual(["Repair Wi-Fi"]);
  });

  it("treats reported inventory as installed even without Mattrax install provenance", async () => {
    const { db, service } = seed();

    db.store.device_application.push({
      deviceId: "device-member",
      organizationId: orgId,
      bundleId: "8a69d345-d564-463c-aff1-a69d9e530f96",
      name: "Chrome",
      lastReportedAt: now,
    });

    const portal = await runAs(
      "self_service.read",
      "getSelfServicePortal",
      service.getSelfServicePortal(request(asMember), orgId),
    );

    expect(portal.applications[0]?.installedDeviceIds).toEqual(["device-member"]);
  });

  it("hides the portal catalogue when the tenant disables the feature", async () => {
    const { service } = seed({ enabled: false });

    const portal = await runAs(
      "self_service.read",
      "getSelfServicePortal",
      service.getSelfServicePortal(request(asMember), orgId),
    );

    expect(portal.enabled).toBe(false);
    expect(portal.devices).toEqual([]);
    expect(portal.applications).toEqual([]);
  });

  it("never exposes another tenant's catalogue or devices", async () => {
    const { service } = seed();

    const portal = await runAs(
      "self_service.read",
      "getSelfServicePortal",
      service.getSelfServicePortal(request(asOutsider), otherOrgId),
    );

    expect(portal.devices).toEqual([]);
    expect(portal.applications).toEqual([]);
  });

  it("refuses an account with no directory link even when items are published", async () => {
    const { service } = seed();

    const portal = await runAs(
      "self_service.read",
      "getSelfServicePortal",
      service.getSelfServicePortal(request(asOwner), orgId),
    );

    expect(portal.devices.map((device) => device.id)).toEqual(["device-owner"]);
    expect(portal.applications).toEqual([]);
  });
});

describe("self-service actions", () => {
  it("installs on the caller's own device and audits the actor", async () => {
    const { db, service } = seed();

    const result = await runAs(
      "self_service.use",
      "installSelfServiceApplication",
      service.installSelfServiceApplication(request(asMember), orgId, "app-1", {
        deviceId: "device-member",
      }),
    );

    expect(result).toMatchObject({ status: "ok", queued: 1, skipped: 0 });
    expect(db.store.device_command).toHaveLength(1);
    expect(db.store.device_command[0]).toMatchObject({
      deviceId: "device-member",
      requestType: "InstallApplication",
    });
    expect(
      db.store.audit_log.filter(
        (row: { action: string }) => row.action === "self_service.application_installed",
      ),
    ).toHaveLength(1);
  });

  it("rejects an install on someone else's device", async () => {
    const { db, service } = seed();

    await expect(
      runAs(
        "self_service.use",
        "installSelfServiceApplication",
        service.installSelfServiceApplication(request(asMember), orgId, "app-1", {
          deviceId: "device-owner",
        }),
      ),
    ).rejects.toMatchObject({ _tag: "EnterpriseNotFound" });
    expect(db.store.device_command).toHaveLength(0);
  });

  it("rejects an unpublished app and a disabled portal", async () => {
    const { service } = seed();

    await expect(
      runAs(
        "self_service.use",
        "installSelfServiceApplication",
        service.installSelfServiceApplication(request(asMember), orgId, "app-2", {
          deviceId: "device-member",
        }),
      ),
    ).rejects.toMatchObject({ _tag: "EnterpriseNotFound" });

    const disabled = seed({ enabled: false }).service;

    await expect(
      runAs(
        "self_service.use",
        "installSelfServiceApplication",
        disabled.installSelfServiceApplication(request(asMember), orgId, "app-1", {
          deviceId: "device-member",
        }),
      ),
    ).rejects.toMatchObject({ _tag: "EnterpriseForbidden" });
  });

  it("runs a published script only when it is assigned to the caller's device", async () => {
    const { db, service } = seed();

    const result = await runAs(
      "self_service.use",
      "runSelfServiceScript",
      service.runSelfServiceScript(request(asMember), orgId, "script-1", {
        deviceId: "device-member",
      }),
    );

    expect(result).toMatchObject({ queued: 1 });
    expect(db.store.script_execution).toHaveLength(1);
    expect(
      db.store.audit_log.filter(
        (row: { action: string }) => row.action === "self_service.script_run",
      ),
    ).toHaveLength(1);

    await expect(
      runAs(
        "self_service.use",
        "runSelfServiceScript",
        service.runSelfServiceScript(request(asMember), orgId, "script-1", {
          deviceId: "device-owner",
        }),
      ),
    ).rejects.toMatchObject({ _tag: "EnterpriseNotFound" });
  });
});

describe("self-service administration", () => {
  it("publishes an item and audits the change", async () => {
    const { db, service } = seed();

    const result = await runAs(
      "self_service.write",
      "patchSelfServiceApplication",
      service.patchSelfServiceApplication(request(asOwner), orgId, "app-2", {
        selfService: true,
        category: "Utilities",
      }),
    );

    expect(result.items.find((item) => item.id === "app-2")).toMatchObject({
      selfService: true,
      category: "Utilities",
    });
    expect(
      db.store.audit_log.filter(
        (row: { action: string }) => row.action === "self_service.application_published",
      ),
    ).toHaveLength(1);
  });

  it("saves settings and validates malformed bookmarks", async () => {
    const { db, service } = seed();

    await expect(
      runAs(
        "self_service.write",
        "patchSelfServiceSettings",
        service.patchSelfServiceSettings(request(asOwner), orgId, {
          links: [{ id: "bad", label: "Bad", url: "not a url" }],
        }),
      ),
    ).rejects.toMatchObject({ _tag: "EnterpriseBadRequest" });
    expect(db.store.organization[0]?.selfServiceLinks).toHaveLength(1);

    const saved = await runAs(
      "self_service.write",
      "patchSelfServiceSettings",
      service.patchSelfServiceSettings(request(asOwner), orgId, {
        intro: "Install what you need",
        links: [{ id: "vpn", label: "VPN guide", url: "https://help.example.test/vpn" }],
      }),
    );

    expect(saved.settings.intro).toBe("Install what you need");
    expect(saved.settings.links).toHaveLength(1);
    expect(
      db.store.audit_log.filter(
        (row: { action: string }) => row.action === "self_service.settings_updated",
      ),
    ).toHaveLength(1);
  });
});
