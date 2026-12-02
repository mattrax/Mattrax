import { describe, expect, it } from "vitest";
import { Effect } from "effect";
import { HttpClient } from "effect/http";
import { makeApnsService } from "@mattrax/apns";
import {
  BUILT_IN_ROLE_PERMISSIONS,
  EnterpriseUnauthorized,
  StepUpRequired,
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
  emailVerifiedBy: "mattrax",
  image: null,
  createdAt: now,
  updatedAt: now,
};

const member = {
  id: "account-member",
  name: "Member",
  email: "member@example.com",
  emailVerified: true,
  emailVerifiedBy: "mattrax",
  image: null,
  createdAt: now,
  updatedAt: now,
};

const ssoVictim = {
  id: "account-sso-victim",
  name: "SSO Victim",
  // The IdP asserted the member's address; Mattrax never verified it.
  email: "member@example.com",
  emailVerified: true,
  emailVerifiedBy: "idp",
  source: "sso",
  image: null,
  createdAt: now,
  updatedAt: now,
};

const unverified = {
  id: "account-unverified",
  name: "Unverified",
  email: "unverified@example.com",
  emailVerified: false,
  emailVerifiedBy: null,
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
  notes: "INTERNAL: vendor licence and support notes.",
  selfServiceDescription: "The public description for end users.",
  selfService: true,
  selfServiceCategory: "Browsers",
  removeOnUnassign: false,
  createdAt: now,
  updatedAt: now,
  ...overrides,
});

const seed = (options: {
  enabled?: boolean;
  selfService?: boolean;
  requireStepUp?: boolean;
} = {}) => {
  const db = makeDb({
    account: [owner, member, ssoVictim, unverified, outsider],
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

      if (session.includes("api-token"))
        return Effect.succeed({
          user: member,
          apiToken: {
            id: "token-1",
            accountId: member.id,
            name: "Other tenant token",
            scopes: ["read", "write"],
            tenantId: otherOrgId,
          },
        });

      const selected = session.includes("member")
        ? member
        : session.includes("outsider")
          ? outsider
          : session.includes("unverified")
            ? unverified
            : session.includes("sso-victim")
              ? ssoVictim
              : owner;

      // Read the live row so a test can model the verification flow updating
      // the account without rebuilding the auth fake.
      return Effect.succeed({
        user: db.store.account.find((row: { id: string }) => row.id === selected.id) ?? selected,
        apiToken: undefined,
      });
    },
    requireStepUp: () =>
      options.requireStepUp === false
        ? Effect.fail(
            new StepUpRequired({
              message: "A fresh step-up is required.",
              action: "self-service-change",
              methods: ["passkey", "totp"],
            }),
          )
        : Effect.void,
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
const asUnverified = { cookie: "mattrax_session=unverified" };
const asSsoVictim = { cookie: "mattrax_session=sso-victim" };
const asApiToken = { cookie: "mattrax_session=api-token" };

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
        (row: { action: string }) => row.action === "script.run_requested",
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

const runEntry = <A, E>(effect: Effect.Effect<A, E, never>) =>
  runEffect(effect.pipe(Effect.provideService(HttpClient.HttpClient, httpClient)));

const directoryPerson = (
  overrides: Partial<{
    readonly id: string;
    readonly organizationId: string;
    readonly name: string;
    readonly email: string;
    readonly externalId: string | null;
    readonly source: string;
    readonly disabled: boolean;
  }>,
) => ({
  id: "directory-sso",
  organizationId: orgId,
  name: "SSO Member",
  email: "sso-member@example.test",
  externalId: "entra-object-member",
  source: "entra",
  disabled: false,
  createdAt: now,
  updatedAt: now,
  ...overrides,
});

const linkDevice = (id: string, _userId: string, organizationId = orgId) => ({
  id,
  organizationId,
  proto: "win",
  status: "enrolled",
  name: id,
  enrolledAt: now,
  lastSeenAt: now,
});

describe("self-service end-user route", () => {
  it("resolves an Entra SSO identity before the email fallback", async () => {
    const { db, service } = seed();

    // The account's email also matches a manual row, but the SSO link is
    // authoritative: only the external-id row's device may appear.
    db.store.sso_identity.push({
      organizationId: orgId,
      objectId: "entra-object-member",
      accountId: member.id,
      createdAt: now,
    });
    db.store.user.push(directoryPerson({}));
    db.store.device.push(linkDevice("device-entra", "directory-sso"));
    db.store.device_user.push({
      organizationId: orgId,
      deviceId: "device-entra",
      userId: "directory-sso",
      source: "entra",
      createdAt: now,
    });

    const entry = await runEntry(service.getSelfServiceEntry(request(asMember), "acme"));

    expect(entry).toMatchObject({
      state: "ok",
      tenantName: "Acme",
      tenantSlug: "acme",
    });
    expect(entry.devices.map((device) => device.id)).toEqual(["device-entra"]);
  });

  it("falls back to a verified email when no SSO identity is linked", async () => {
    const { service } = seed();

    const entry = await runEntry(service.getSelfServiceEntry(request(asOwner), "acme"));

    expect(entry.state).toBe("ok");
    expect(entry.devices.map((device) => device.id)).toEqual(["device-owner"]);
  });

  it("rejects an unverified email even when a directory row matches", async () => {
    const { db, service } = seed();

    db.store.user.push(
      directoryPerson({
        id: "directory-unverified",
        email: unverified.email,
        externalId: null,
        source: "manual",
      }),
    );

    await expect(
      runEntry(service.getSelfServiceEntry(request(asUnverified), "acme")),
    ).rejects.toMatchObject({ _tag: "EnterpriseForbidden" });
  });

  it("fails closed when the strongest match identifies two people", async () => {
    const { db, service } = seed();

    db.store.user.push(
      directoryPerson({ id: "directory-a", email: member.email }),
      directoryPerson({ id: "directory-b", email: member.email }),
    );

    const entry = await runEntry(service.getSelfServiceEntry(request(asMember), "acme"));

    expect(entry.state).toBe("unavailable");
    expect(entry.devices).toEqual([]);
    expect(entry.applications).toEqual([]);
  });

  it("shows the unavailable state to an account outside the directory", async () => {
    const { service } = seed();

    const entry = await runEntry(service.getSelfServiceEntry(request(asOutsider), "acme"));

    expect(entry.state).toBe("unavailable");
    expect(entry.devices).toEqual([]);
  });

  it("refuses a portal slug where the account is not a directory person", async () => {
    const { db, service } = seed();

    const entry = await runEntry(service.getSelfServiceEntry(request(asMember), "other"));

    expect(entry.state).toBe("unavailable");
    expect(entry.devices).toEqual([]);
    expect(entry.applications).toEqual([]);

    // An action cannot be used to probe or reach another tenant either.
    await expect(
      runEntry(
        service.installSelfServiceEntryApplication(request(asMember), "other", "app-other", {
          deviceId: "device-member",
        }),
      ),
    ).rejects.toMatchObject({ _tag: "EnterpriseForbidden" });

    expect(db.store.device_command).toHaveLength(0);
  });

  it("never crosses into another tenant's portal data", async () => {
    const { db, service } = seed();

    // The member's email exists in the other tenant's directory and owns a
    // device there; visiting that slug from this account must reveal neither.
    db.store.user.push(
      directoryPerson({
        id: "directory-other",
        organizationId: otherOrgId,
        email: member.email,
        externalId: null,
        source: "manual",
      }),
    );
    db.store.device.push(linkDevice("device-other-member", "directory-other", otherOrgId));
    db.store.device_user.push({
      organizationId: otherOrgId,
      deviceId: "device-other-member",
      userId: "directory-other",
      source: "manual",
      createdAt: now,
    });

    const entry = await runEntry(service.getSelfServiceEntry(request(asMember), "other"));

    expect(entry).toMatchObject({ state: "ok", tenantSlug: "other" });
    expect(entry.devices.map((device) => device.id)).toEqual(["device-other-member"]);

    // The other direction: the other tenant's member cannot see Acme's portal.
    const outsiderEntry = await runEntry(
      service.getSelfServiceEntry(request(asOutsider), "acme"),
    );

    expect(outsiderEntry.state).toBe("unavailable");
    expect(outsiderEntry.devices).toEqual([]);
  });

  it("gives a disabled directory person nothing", async () => {
    const { db, service } = seed();
    const row = db.store.user.find((candidate: { id: string }) => candidate.id === "directory-member");

    row!.disabled = true;

    const entry = await runEntry(service.getSelfServiceEntry(request(asMember), "acme"));

    expect(entry.state).toBe("unavailable");
    expect(entry.devices).toEqual([]);
    expect(entry.applications).toEqual([]);
  });

  it("shows the not-enabled state to everyone when the tenant switch is off", async () => {
    const { service } = seed({ enabled: false });

    for (const session of [asMember, asOwner, asOutsider]) {
      const entry = await runEntry(service.getSelfServiceEntry(request(session), "acme"));

      expect(entry.state).toBe("not_enabled");
      expect(entry.devices).toEqual([]);
      expect(entry.applications).toEqual([]);
    }
  });

  it("installs on the caller's own device through the end-user route", async () => {
    const { db, service } = seed();

    const result = await runEntry(
      service.installSelfServiceEntryApplication(request(asMember), "acme", "app-1", {
        deviceId: "device-member",
      }),
    );

    expect(result).toMatchObject({ status: "ok", queued: 1, skipped: 0 });
    expect(db.store.device_command).toHaveLength(1);

    const audit = db.store.audit_log.find(
      (row: { action: string }) => row.action === "self_service.application_installed",
    );

    expect(audit).toMatchObject({
      actorAccountId: member.id,
      organizationId: orgId,
    });
    expect(audit?.metadata).toMatchObject({
      deviceId: "device-member",
      directoryUserId: "directory-member",
      directoryUserSource: "manual",
    });
  });

  it("refuses end-user actions for unavailable, disabled and unenabled visitors", async () => {
    const { db, service } = seed();

    await expect(
      runEntry(
        service.installSelfServiceEntryApplication(request(asOutsider), "acme", "app-1", {
          deviceId: "device-member",
        }),
      ),
    ).rejects.toMatchObject({ _tag: "EnterpriseForbidden" });

    await expect(
      runEntry(
        service.installSelfServiceEntryApplication(request(asMember), "acme", "app-1", {
          deviceId: "device-owner",
        }),
      ),
    ).rejects.toMatchObject({ _tag: "EnterpriseNotFound" });

    const memberRow = db.store.user.find(
      (candidate: { id: string }) => candidate.id === "directory-member",
    );
    memberRow!.disabled = true;

    await expect(
      runEntry(
        service.runSelfServiceEntryScript(request(asMember), "acme", "script-1", {
          deviceId: "device-member",
        }),
      ),
    ).rejects.toMatchObject({ _tag: "EnterpriseForbidden" });

    expect(db.store.device_command).toHaveLength(0);
    expect(db.store.script_execution).toHaveLength(0);

    const disabledTenant = seed({ enabled: false }).service;

    await expect(
      runEntry(
        disabledTenant.installSelfServiceEntryApplication(request(asMember), "acme", "app-1", {
          deviceId: "device-member",
        }),
      ),
    ).rejects.toMatchObject({ _tag: "EnterpriseForbidden" });
  });

  it("runs a published script on the caller's own device through the end-user route", async () => {
    const { db, service } = seed();

    const result = await runEntry(
      service.runSelfServiceEntryScript(request(asMember), "acme", "script-1", {
        deviceId: "device-member",
      }),
    );

    expect(result).toMatchObject({ queued: 1 });
    expect(db.store.script_execution).toHaveLength(1);

    const audit = db.store.audit_log.find(
      (row: { action: string }) => row.action === "script.run_requested",
    );

    expect(audit?.metadata).toMatchObject({ directoryUserId: "directory-member" });
  });
});

describe("self-service identity hardening", () => {
  it("never falls back to email for an SSO-provisioned account with a victim email", async () => {
    const { db, service } = seed();

    const entry = await runEntry(service.getSelfServiceEntry(request(asSsoVictim), "acme"));

    expect(entry.state).toBe("unavailable");
    expect(entry.devices).toEqual([]);
    expect(entry.applications).toEqual([]);

    await expect(
      runEntry(
        service.installSelfServiceEntryApplication(request(asSsoVictim), "acme", "app-1", {
          deviceId: "device-member",
        }),
      ),
    ).rejects.toMatchObject({ _tag: "EnterpriseForbidden" });

    await expect(
      runEntry(
        service.runSelfServiceEntryScript(request(asSsoVictim), "acme", "script-1", {
          deviceId: "device-member",
        }),
      ),
    ).rejects.toMatchObject({ _tag: "EnterpriseForbidden" });

    expect(db.store.device_command).toHaveLength(0);
    expect(db.store.script_execution).toHaveLength(0);
  });

  it("resolves a legacy account by email only after it is reverified", async () => {
    const { db, service } = seed();
    const account = db.store.account.find(
      (candidate: { id: string }) => candidate.id === member.id,
    );

    account!.emailVerifiedBy = null;

    const before = await runEntry(service.getSelfServiceEntry(request(asMember), "acme"));

    expect(before.state).toBe("unavailable");

    // This is the value the Mattrax verification flow writes.
    account!.emailVerifiedBy = "mattrax";

    const after = await runEntry(service.getSelfServiceEntry(request(asMember), "acme"));

    expect(after.state).toBe("ok");
    expect(after.devices.map((device) => device.id)).toEqual(["device-member"]);
  });

  it("does not fall back to email when an SSO link points at a removed person", async () => {
    const { db, service } = seed();

    db.store.sso_identity.push({
      organizationId: orgId,
      objectId: "removed-object",
      accountId: member.id,
      createdAt: now,
    });

    const entry = await runEntry(service.getSelfServiceEntry(request(asMember), "acme"));

    expect(entry.state).toBe("unavailable");
    expect(entry.devices).toEqual([]);
  });

  it("fails closed when two SSO links resolve to different people", async () => {
    const { db, service } = seed();

    for (const suffix of ["a", "b"]) {
      db.store.sso_identity.push({
        organizationId: orgId,
        objectId: `object-${suffix}`,
        accountId: member.id,
        createdAt: now,
      });
      db.store.user.push(
        directoryPerson({
          id: `directory-sso-${suffix}`,
          email: `sso-${suffix}@example.test`,
          externalId: `object-${suffix}`,
        }),
      );
    }

    const entry = await runEntry(service.getSelfServiceEntry(request(asMember), "acme"));

    expect(entry.state).toBe("unavailable");
    expect(entry.devices).toEqual([]);
  });

  it("ignores an external id that belongs to another tenant", async () => {
    const { db, service } = seed();

    db.store.sso_identity.push({
      organizationId: orgId,
      objectId: "cross-org-object",
      accountId: member.id,
      createdAt: now,
    });
    db.store.user.push(
      directoryPerson({
        id: "directory-cross-org",
        organizationId: otherOrgId,
        email: "cross-org@example.test",
        externalId: "cross-org-object",
      }),
    );

    const entry = await runEntry(service.getSelfServiceEntry(request(asMember), "acme"));

    expect(entry.state).toBe("unavailable");
    expect(entry.devices).toEqual([]);
  });
});

describe("self-service entry hardening", () => {
  it("rejects bearer credentials and requires a signed-in session", async () => {
    const { service } = seed();

    await expect(
      runEntry(service.getSelfServiceEntry(request(asApiToken), "acme")),
    ).rejects.toMatchObject({ _tag: "EnterpriseForbidden" });

    await expect(
      runEntry(
        service.installSelfServiceEntryApplication(request(asApiToken), "acme", "app-1", {
          deviceId: "device-member",
        }),
      ),
    ).rejects.toMatchObject({ _tag: "EnterpriseForbidden" });

    await expect(
      runEntry(service.getSelfServiceEntry(request({ cookie: "mattrax_session=anonymous" }), "acme")),
    ).rejects.toMatchObject({ _tag: "EnterpriseUnauthorized" });
  });

  it("honours the tenant MFA requirement", async () => {
    const { db, service } = seed();

    db.store.organization[0]!.requireMfa = true;

    await expect(
      runEntry(service.getSelfServiceEntry(request(asMember), "acme")),
    ).rejects.toMatchObject({ _tag: "EnterpriseForbidden" });
  });

  it("normalises the slug and matches a case-changed email", async () => {
    const { db, service } = seed();
    const ownerRow = db.store.user.find(
      (candidate: { id: string }) => candidate.id === "directory-owner",
    );

    ownerRow!.email = "OWNER@EXAMPLE.COM";

    const entry = await runEntry(service.getSelfServiceEntry(request(asOwner), "ACME"));

    expect(entry.state).toBe("ok");
    expect(entry.tenantSlug).toBe("acme");
    expect(entry.devices.map((device) => device.id)).toEqual(["device-owner"]);
  });

  it("hides unpublished apps and scripts from entry actions", async () => {
    const { db, service } = seed();

    db.store.script.push({
      id: "script-hidden",
      organizationId: orgId,
      name: "Hidden",
      description: "Not published",
      language: "pwsh",
      body: "Write-Host hidden",
      runAs: "root",
      timeoutSeconds: 300,
      environment: [],
      triggerType: "manual",
      intervalSeconds: null,
      cronExpression: null,
      enabled: true,
      selfService: false,
      selfServiceCategory: null,
      createdByAccountId: owner.id,
      createdAt: now,
      updatedAt: now,
    });
    db.store.script_assignment.push({
      scriptId: "script-hidden",
      organizationId: orgId,
      targetType: "device",
      targetId: "device-member",
      createdAt: now,
    });

    await expect(
      runEntry(
        service.installSelfServiceEntryApplication(request(asMember), "acme", "app-2", {
          deviceId: "device-member",
        }),
      ),
    ).rejects.toMatchObject({ _tag: "EnterpriseNotFound" });

    await expect(
      runEntry(
        service.runSelfServiceEntryScript(request(asMember), "acme", "script-hidden", {
          deviceId: "device-member",
        }),
      ),
    ).rejects.toMatchObject({ _tag: "EnterpriseNotFound" });

    expect(db.store.device_command).toHaveLength(0);
    expect(db.store.script_execution).toHaveLength(0);
  });

  it("rejects a script run on a device linked to someone else", async () => {
    const { db, service } = seed();

    await expect(
      runEntry(
        service.runSelfServiceEntryScript(request(asMember), "acme", "script-1", {
          deviceId: "device-owner",
        }),
      ),
    ).rejects.toMatchObject({ _tag: "EnterpriseNotFound" });

    expect(db.store.script_execution).toHaveLength(0);
  });

  it("hides scripts when the tenant disables them", async () => {
    const { db, service } = seed();

    db.store.organization[0]!.scriptsEnabled = false;

    const entry = await runEntry(service.getSelfServiceEntry(request(asMember), "acme"));

    expect(entry.state).toBe("ok");
    expect(entry.scripts).toEqual([]);

    await expect(
      runEntry(
        service.runSelfServiceEntryScript(request(asMember), "acme", "script-1", {
          deviceId: "device-member",
        }),
      ),
    ).rejects.toMatchObject({ _tag: "EnterpriseForbidden" });
  });

  it("returns only end-user fields and public copy", async () => {
    const { service } = seed();

    const entry = await runEntry(service.getSelfServiceEntry(request(asMember), "acme"));
    const serialized = JSON.stringify(entry);

    expect(entry.applications[0]).toMatchObject({
      name: "Chrome",
      description: "The public description for end users.",
      pendingDeviceIds: [],
      installedDeviceIds: [],
    });
    expect(serialized).not.toContain("INTERNAL");
    expect(serialized).not.toContain("notes");
    expect(serialized).not.toContain("installers");
    expect(serialized).not.toContain("r2Key");
    expect(serialized).not.toContain("body");
    expect(serialized).not.toContain("availabilityReason");
  });

  it("separates a queued install from a reported one", async () => {
    const { db, service } = seed();

    await runEntry(
      service.installSelfServiceEntryApplication(request(asMember), "acme", "app-1", {
        deviceId: "device-member",
      }),
    );

    const entry = await runEntry(service.getSelfServiceEntry(request(asMember), "acme"));

    expect(entry.applications[0]).toMatchObject({
      installedDeviceIds: [],
      pendingDeviceIds: ["device-member"],
    });
    expect(entry.devices[0]?.installedApplicationIds).toEqual([]);
    expect(db.store.device_application).toEqual([]);
  });
});

describe("self-service script approvals", () => {
  it("enforces a script.run approval policy instead of bypassing the admin path", async () => {
    const { db, service } = seed();

    db.store.approval_policy.push({
      id: "policy-script-run",
      organizationId: orgId,
      action: "script.run",
      scopeType: "tenant",
      scopeId: null,
      approverPermission: null,
      approverRole: "admin",
      approvalsRequired: 1,
      createdByAccountId: owner.id,
      createdAt: now,
      updatedAt: now,
    });

    await expect(
      runEntry(
        service.runSelfServiceEntryScript(request(asMember), "acme", "script-1", {
          deviceId: "device-member",
        }),
      ),
    ).rejects.toMatchObject({ code: "approval_required" });

    expect(db.store.script_execution).toHaveLength(0);
    expect(db.store.approval_request).toHaveLength(1);
    expect(db.store.approval_request[0]).toMatchObject({
      action: "script.run",
      requestedByAccountId: member.id,
      status: "pending",
    });
  });

  it("lets the requester watch their approval and retry once it is approved", async () => {
    const { db, service } = seed();

    db.store.approval_policy.push({
      id: "policy-script-run",
      organizationId: orgId,
      action: "script.run",
      scopeType: "tenant",
      scopeId: null,
      approverPermission: null,
      approverRole: "admin",
      approvalsRequired: 1,
      createdByAccountId: owner.id,
      createdAt: now,
      updatedAt: now,
    });

    await expect(
      runEntry(
        service.runSelfServiceEntryScript(request(asMember), "acme", "script-1", {
          deviceId: "device-member",
        }),
      ),
    ).rejects.toMatchObject({ code: "approval_required" });

    const requestRow = db.store.approval_request[0]!;
    const pending = await runEntry(
      service.getSelfServiceEntryApproval(
        request(asMember),
        "acme",
        requestRow.id,
      ),
    );

    expect(pending).toMatchObject({
      id: requestRow.id,
      action: "script.run",
      status: "pending",
      approvalsRequired: 1,
      approvalsReceived: 0,
      canRetry: false,
    });

    // Another account cannot read the request, even in the same tenant.
    await expect(
      runEntry(service.getSelfServiceEntryApproval(request(asOwner), "acme", requestRow.id)),
    ).rejects.toMatchObject({ _tag: "EnterpriseNotFound" });

    requestRow.status = "approved";
    const approved = await runEntry(
      service.getSelfServiceEntryApproval(request(asMember), "acme", requestRow.id),
    );

    expect(approved).toMatchObject({ status: "approved", canRetry: true });

    const retried = await runEntry(
      service.runSelfServiceEntryScript(
        request({ ...asMember, "x-mattrax-approval": requestRow.id }),
        "acme",
        "script-1",
        { deviceId: "device-member" },
      ),
    );

    expect(retried).toMatchObject({ queued: 1 });
    expect(db.store.script_execution).toHaveLength(1);
    expect(requestRow.consumedAt).not.toBeNull();
  });
});

describe("self-service presentation safety", () => {
  it("disables an unavailable app and uses end-user-safe wording", async () => {
    const { db, service } = seed();
    const app = db.store.application.find((row: { id: string }) => row.id === "app-1");

    app!.availability = "unavailable";
    app!.availabilityReason = "VPP token inactive: vendor account suspended";

    const entry = await runEntry(service.getSelfServiceEntry(request(asMember), "acme"));

    expect(entry.applications[0]).toMatchObject({
      eligibleDeviceIds: [],
      unavailableReason: "This app is not currently available. Ask your administrator for help.",
    });
    expect(JSON.stringify(entry)).not.toContain("VPP token");

    await expect(
      runEntry(
        service.installSelfServiceEntryApplication(request(asMember), "acme", "app-1", {
          deviceId: "device-member",
        }),
      ),
    ).rejects.toMatchObject({
      _tag: "EnterpriseBadRequest",
      message: "This app is not currently available. Ask your administrator for help.",
    });
  });

  it("does not report an unpublished app id as installed", async () => {
    const { db, service } = seed();

    db.store.device_application.push({
      deviceId: "device-member",
      organizationId: orgId,
      bundleId: "com.example.hidden",
      name: "Hidden",
      lastReportedAt: now,
    });
    const hidden = db.store.application.find((row: { id: string }) => row.id === "app-2");
    hidden!.bundleId = "com.example.hidden";

    const entry = await runEntry(service.getSelfServiceEntry(request(asMember), "acme"));

    expect(entry.devices[0]?.installedApplicationIds).toEqual([]);
  });
});

describe("self-service configuration step-up", () => {
  it("requires a fresh step-up before enabling the portal", async () => {
    const { db, service } = seed({ enabled: false, requireStepUp: false });

    await expect(
      runAs(
        "self_service.write",
        "patchSelfServiceSettings",
        service.patchSelfServiceSettings(request(asOwner), orgId, { enabled: true }),
      ),
    ).rejects.toMatchObject({ _tag: "StepUpRequired" });

    expect(db.store.organization[0]!.selfServiceEnabled).toBe(false);
  });
});
