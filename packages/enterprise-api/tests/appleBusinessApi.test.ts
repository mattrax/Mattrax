import type { Schema } from "effect";
import { Effect } from "effect";
import { describe, expect, it } from "vitest";
import {
  EnterpriseBadRequest,
  EnterpriseForbidden,
  EnterpriseNotConfigured,
  EnterpriseNotFound,
  EnterpriseUnauthorized,
} from "@mattrax/enterprise-domain";
import { sealVppToken } from "@mattrax/apple-business-manager";
import { signAppleWatchProfileToken } from "@mattrax/dm-apple";
import {
  APPLICATION_UPLOAD_MAX_BYTES,
  appleEnrollmentProfileResponse,
  applicationUploadLimitProblem,
  createEnterpriseService,
} from "@mattrax/enterprise-api";
import {
  makeDb,
  request,
  runEffect,
  schema,
  makeTestR2,
  makeTestEnterpriseConfig,
} from "./helpers.js";

const authSecret = "abm-api-test-secret";

const organizationId = "org-1";

const otherOrganizationId = "org-2";

const bytesToBase64 = (bytes: Uint8Array) => {
  let binary = "";

  for (const byte of bytes) binary += String.fromCharCode(byte);

  return btoa(binary);
};

const makePrivateKeyPem = async () => {
  const pair = await crypto.subtle.generateKey({ name: "ECDSA", namedCurve: "P-256" }, true, [
    "sign",
    "verify",
  ]);

  const pkcs8 = await crypto.subtle.exportKey("pkcs8", pair.privateKey);

  return `-----BEGIN PRIVATE KEY-----\n${bytesToBase64(new Uint8Array(pkcs8))
    .match(/.{1,64}/g)!
    .join("\n")}\n-----END PRIVATE KEY-----`;
};

const credentialJson = async () => ({
  clientId: "BUSINESSAPI.11111111-2222-3333-4444-555555555555",
  keyId: "key-1",
  privateKey: await makePrivateKeyPem(),
  scope: "business.api",
});

const vppToken = () =>
  btoa(
    JSON.stringify({
      token: "vpp-org-token",
      expDate: "2030-11-08T22:33:22+0000",
      orgName: "ORG12345",
    }),
  );

const jsonResponse = (body: Schema.Json, status = 200) =>
  new Response(JSON.stringify(body), {
    status,
    headers: { "content-type": "application/json" },
  });

const makeFetch = () => {
  const calls: string[] = [];

  const fetchImpl = (async (input: RequestInfo | URL) => {
    const url = String(input);
    calls.push(url);

    if (url.includes("appleid.apple.com"))
      return jsonResponse({ access_token: "roster-access-token", expires_in: 3600 });

    if (url.includes("/rosterapi/v1/organization"))
      return jsonResponse({ id: "asm-org-1", name: "Acme School", type: "School" });

    if (url.includes("/rosterapi/v1/users"))
      return jsonResponse({
        users: [
          {
            id: "asm-user-1",
            givenName: "Ada",
            familyName: "Lovelace",
            email: "ada@acme.test",
            roles: ["Student"],
          },
        ],
        moreToFollow: false,
      });

    if (url.includes("/rosterapi/v1/classes"))
      return jsonResponse({
        classes: [
          {
            id: "asm-class-1",
            displayName: "Maths",
            studentIds: ["asm-user-1"],
            instructorIds: [],
          },
        ],
        moreToFollow: false,
      });

    if (url.includes("/auth/oauth2/token"))
      return jsonResponse({
        access_token: "apple-access-token",
        token_type: "Bearer",
        expires_in: 3600,
        scope: "business.api",
      });

    if (url.includes("/orgDevices"))
      return jsonResponse({
        data: [
          {
            id: "SERIAL-1",
            attributes: {
              serialNumber: "SERIAL-1",
              deviceModel: 'MacBook Pro 14"',
              productFamily: "Mac",
              status: "ASSIGNED",
              updatedDateTime: "2026-01-02T03:04:05Z",
            },
          },
        ],
      });

    if (url.includes("/mdmServers"))
      return jsonResponse({
        data: [
          {
            id: "mdm-server-1",
            attributes: { serverName: "Mattrax Acme", serverType: "MDM", status: "ACTIVE" },
          },
        ],
      });

    if (url.includes("/orgDeviceActivities"))
      return jsonResponse({ data: { id: "activity-1", attributes: { status: "IN_PROGRESS" } } });

    if (url.includes("/v2/status"))
      return jsonResponse({ eventStatus: "COMPLETE", numCompleted: 1, failures: [] });

    if (url.includes("/v2/assets/associate")) return jsonResponse({ eventId: "associate-event-1" });

    if (url.includes("/v2/assets/disassociate"))
      return jsonResponse({ eventId: "disassociate-event-1" });

    if (url.includes("/v2/assets"))
      return jsonResponse({
        assets: [
          {
            adamId: "361309726",
            totalCount: 5,
            availableCount: 5,
            assignedCount: 0,
            retiredCount: 0,
            pricingParam: "STDQ",
            deviceAssignable: true,
            revocable: true,
            productType: "App",
            supportedPlatforms: ["iOS"],
          },
        ],
        currentPageIndex: 0,
        totalPages: 1,
      });

    return jsonResponse({ errors: [{ detail: `Unexpected ${url}` }] }, 500);
  }) satisfies typeof globalThis.fetch;

  return { fetchImpl, calls };
};

const makeContext = async (
  overrides: {
    readonly android?: Parameters<typeof makeTestEnterpriseConfig>[0]["android"];
  } = {},
) => {
  const db = makeDb();
  const now = new Date();

  const user = {
    id: "user-1",
    name: "Owner",
    email: "owner@example.com",
    emailVerified: true,
    image: null,
    createdAt: now,
    updatedAt: now,
  };

  db.store.account.push(user);

  for (const id of [organizationId, otherOrganizationId]) {
    db.store.organization.push({
      id,
      name: id === organizationId ? "Acme" : "Other",
      slug: id,
      createdAt: now,
      updatedAt: now,
    });
  }

  db.store.member.push(
    {
      id: "member-1",
      organizationId,
      accountId: user.id,
      role: "owner",
      createdAt: now,
      updatedAt: now,
    },
    {
      id: "member-2",
      organizationId: otherOrganizationId,
      accountId: user.id,
      role: "owner",
      createdAt: now,
      updatedAt: now,
    },
  );
  db.store.apple_push_certificate.push({
    organizationId,
    email: "owner@example.com",
    topic: "com.apple.mgmt.External.acme",
    certPem: "-----BEGIN CERTIFICATE-----\nMIIB\n-----END CERTIFICATE-----",
    updatedAt: now,
  });
  db.store.device.push({
    id: "device-1",
    organizationId,
    proto: "apple",
    status: "enrolled",
    name: "Mac 1",
    serial: "SERIAL-1",
    osEdition: "macOS",
    osVersion: "14.0",
    enrolledAt: now,
    lastSeenAt: now,
  });
  db.store.application.push({
    id: "app-1",
    organizationId,
    name: "Pages",
    platform: "apple",
    source: "store",
    storeId: "361309726",
    createdAt: now,
    updatedAt: now,
  });
  db.store.application_device.push({ deviceId: "device-1", applicationId: "app-1" });

  const auth = {
    requireUser: (input: any) => {
      const headers = input instanceof Request ? Object.fromEntries(input.headers) : input.headers;

      return headers.cookie
        ? Effect.succeed({ user, apiToken: undefined })
        : Effect.fail(new EnterpriseUnauthorized({ message: "Unauthenticated" }));
    },
    listApiTokens: () => Effect.succeed({ tokens: [] }),
    createApiToken: () => Effect.die("not used"),
    revokeApiToken: () => Effect.succeed({ status: "ok" }),
    requestEmailChange: () => Effect.succeed({ status: "ok" }),
    requireStepUp: () => Effect.void,
    verifyEmailChange: () => Effect.succeed({ status: "ok" }),
  };

  const { fetchImpl } = makeFetch();

  const service = createEnterpriseService(
    makeTestEnterpriseConfig({
      // SAFETY: the in-memory fake implements the query/insert/update surface the
      // service uses at runtime, but not the full `Db` service type.
      db,
      schema,
      origin: "https://enterprise.test",
      // SAFETY: this test never reaches R2; the service only stores the binding.
      r2: makeTestR2(),
      // SAFETY: the fake only implements the auth methods this test exercises.
      auth: auth as any,
      authSecret,
      appleApi: { fetch: fetchImpl },
      android: overrides.android,
    }),
  );

  return { db, service, headers: { cookie: "mattrax_session=test" } };
};

describe("application upload limits", () => {
  it("rejects an oversized base64 body before decoding it", () => {
    expect(applicationUploadLimitProblem(64)).toBeUndefined();
    expect(applicationUploadLimitProblem(APPLICATION_UPLOAD_MAX_BYTES)).toBeUndefined();
    expect(applicationUploadLimitProblem(APPLICATION_UPLOAD_MAX_BYTES * 2)).toContain("too large");
  });
});

describe("Apple Business Manager API flow", () => {
  it("uploads, syncs, assigns and serves a tenant-scoped ADE profile", async () => {
    const { db, service, headers } = await makeContext();

    const info = await runEffect(
      service.uploadAppleBusinessManagerToken(request(headers), organizationId, {
        content: JSON.stringify(await credentialJson()),
      }),
    );

    expect(info).toMatchObject({ configured: true, status: "active", credentialType: "abm_api" });

    const sync = await runEffect(
      service.syncAppleBusinessManager(request(headers), organizationId),
    );

    expect(sync).toMatchObject({ devices: 1, assigned: 1, unassigned: 0 });
    expect(db.store.abm_device[0]).toMatchObject({
      organizationId,
      serial: "SERIAL-1",
      deviceId: "device-1",
    });

    const assigned = await runEffect(
      service.assignAppleBusinessManagerDevice(request(headers), organizationId, "SERIAL-1"),
    );

    expect(assigned).toMatchObject({ status: "ok", mdmServerId: "mdm-server-1" });

    const link = await runEffect(
      service.getAbmDeviceProfileUrl(request(headers), organizationId, "SERIAL-1"),
    );

    const token = decodeURIComponent(link.url.split("/api/v1/abm/ade/")[1]);
    const profile = await runEffect(service.getAdeEnrollmentProfile(token));
    const plist = new TextDecoder().decode(profile.profile);

    expect(profile.filename).toBe("serial-1.mobileconfig");
    expect(plist).toContain("com.apple.mgmt.External.acme");
    expect(plist).toContain(`com.mattrax.ade.${link.profileUuid}`);
    expect(plist).toContain("com.apple.security.scep");
  });

  it("creates an application with several installers and replaces them on patch", async () => {
    const { db, service, headers } = await makeContext();

    const created = await runEffect(
      service.createApplication(request(headers), organizationId, {
        name: "Multi installer",
        installers: [
          {
            platform: "apple",
            source: "manifest",
            bundleId: "com.example.multi",
            version: "2.0",
            manifestUrl: "https://example.com/2.plist",
            minOsVersion: "14.0",
          },
          {
            platform: "apple",
            source: "store",
            bundleId: "com.example.multi",
            version: "3.0",
            storeId: "123456",
            priority: 10,
          },
        ],
      }),
    );

    const first = await runEffect(
      service.getApplication(request(headers), organizationId, created.id),
    );

    expect(first.installers).toHaveLength(2);
    expect(first.installers.map((installer) => installer.source)).toEqual(["store", "manifest"]);

    await runEffect(
      service.saveApplication(request(headers), organizationId, created.id, {
        installers: [
          {
            id: first.installers[1].id,
            platform: "apple",
            source: "manifest",
            bundleId: "com.example.multi",
            version: "2.1",
            manifestUrl: "https://example.com/2.1.plist",
          },
        ],
      }),
    );

    const second = await runEffect(
      service.getApplication(request(headers), organizationId, created.id),
    );

    expect(second.installers).toHaveLength(1);
    expect(second.installers[0]).toMatchObject({
      version: "2.1",
      manifestUrl: "https://example.com/2.1.plist",
    });
    expect(db.store.application_installer).toHaveLength(1);
  });

  it("clears a stale provisioning expiry when an installer stops being an upload", async () => {
    const { db, service, headers } = await makeContext();
    const now = new Date();

    db.store.application.push({
      id: "app-switch",
      organizationId,
      name: "Switch",
      platform: "apple",
      bundleId: "com.example.switch",
      version: "1.0",
      source: "upload",
      createdAt: now,
      updatedAt: now,
    });
    db.store.application_installer.push({
      id: "installer-switch",
      organizationId,
      applicationId: "app-switch",
      platform: "apple",
      source: "upload",
      bundleId: "com.example.switch",
      version: "1.0",
      manifestUrl: null,
      storeId: null,
      fileName: "Switch.ipa",
      contentType: "application/octet-stream",
      size: 3,
      sha256: "e".repeat(64),
      r2Key: "a/org-1/installer-switch/sha",
      minOsVersion: null,
      requiredCapability: null,
      priority: 0,
      provisioningExpiresAt: new Date("2027-01-01T00:00:00.000Z"),
      createdAt: now,
      updatedAt: now,
    });

    await runEffect(
      service.saveApplication(request(headers), organizationId, "app-switch", {
        installers: [
          {
            id: "installer-switch",
            platform: "apple",
            source: "manifest",
            bundleId: "com.example.switch",
            version: "2.0",
            manifestUrl: "https://example.test/switch.plist",
          },
        ],
      }),
    );

    expect(db.store.application_installer[0]).toMatchObject({
      source: "manifest",
      provisioningExpiresAt: null,
    });
  });

  it("scopes ABM reads and writes to the tenant", async () => {
    const { service, headers } = await makeContext();
    await expect(
      runEffect(service.getAbmDevice(request(headers), otherOrganizationId, "SERIAL-1")),
    ).rejects.toBeInstanceOf(EnterpriseNotFound);
    await expect(
      runEffect(service.syncAppleBusinessManager(request(headers), otherOrganizationId)),
    ).rejects.toBeInstanceOf(EnterpriseNotConfigured);
  });

  it("uploads and syncs Apps and Books, then installs with a consumed licence", async () => {
    const { db, service, headers } = await makeContext();

    const vpp = await runEffect(
      service.uploadVppToken(request(headers), organizationId, { content: vppToken() }),
    );

    expect(vpp).toMatchObject({ configured: true, status: "active", appleOrgId: "ORG12345" });

    const synced = await runEffect(service.syncVpp(request(headers), organizationId));
    expect(synced).toMatchObject({ assets: 1, totalLicenses: 5, availableLicenses: 5 });

    const result = await runEffect(
      service.installApplication(request(headers), organizationId, "app-1"),
    );

    expect(result).toMatchObject({ status: "ok", queued: 1, skipped: 0 });
    expect(db.store.device_vpp_assignment[0]).toMatchObject({
      organizationId,
      deviceId: "device-1",
      adamId: "361309726",
      state: "assigned",
    });
    expect(db.store.vpp_asset[0]).toMatchObject({ availableLicenses: 4, assignedLicenses: 1 });
    expect(db.store.device_command[0]).toMatchObject({
      requestType: "InstallApplication",
      deviceId: "device-1",
    });
    expect(db.store.device_command[0].payload.iTunesStoreID).toBe(361309726);
  });

  it("installs and releases a VPP app through the asset endpoint", async () => {
    const { db, service, headers } = await makeContext();
    await runEffect(
      service.uploadVppToken(request(headers), organizationId, { content: vppToken() }),
    );
    await runEffect(service.syncVpp(request(headers), organizationId));

    const installed = await runEffect(
      service.installVppAsset(request(headers), organizationId, "361309726", {
        devices: ["device-1"],
      }),
    );

    expect(installed).toMatchObject({ status: "ok", assigned: 1, queued: 1, failed: 0 });
    expect(db.store.device_command[0]).toMatchObject({ requestType: "InstallApplication" });

    const released = await runEffect(
      service.releaseVppAsset(request(headers), organizationId, "361309726", {
        devices: ["device-1"],
      }),
    );

    expect(released).toMatchObject({ status: "ok", released: 1, failed: 0 });
    expect(db.store.vpp_asset[0]).toMatchObject({ availableLicenses: 5, assignedLicenses: 0 });
  });

  it("assigns a user licence to the person's Apple Account and installs on their linked device", async () => {
    const { db, service, headers } = await makeContext();
    const at = new Date();

    db.store.user.push({
      id: "user-directory-1",
      organizationId,
      name: "Alice",
      email: "alice@example.com",
      source: "manual",
      disabled: false,
      externalId: null,
      createdAt: at,
      updatedAt: at,
    });
    db.store.device_user.push({
      organizationId,
      deviceId: "device-1",
      userId: "user-directory-1",
      source: "manual",
      createdAt: at,
    });

    await runEffect(
      service.uploadVppToken(request(headers), organizationId, { content: vppToken() }),
    );
    await runEffect(service.syncVpp(request(headers), organizationId));

    const assigned = await runEffect(
      service.assignVppUsers(request(headers), organizationId, "361309726", {
        users: ["user-directory-1"],
      }),
    );

    expect(assigned).toMatchObject({ status: "ok", assigned: 1, queued: 1, failed: 0 });
    expect(db.store.user_vpp_assignment[0]).toMatchObject({
      organizationId,
      userId: "user-directory-1",
      adamId: "361309726",
      clientUserId: "alice@example.com",
      state: "assigned",
    });
    expect(db.store.vpp_asset[0]).toMatchObject({ availableLicenses: 4, assignedLicenses: 1 });
    expect(db.store.device_command[0]).toMatchObject({
      requestType: "InstallApplication",
      deviceId: "device-1",
    });

    const listed = await runEffect(service.listVppAssignments(request(headers), organizationId));
    expect(listed.userAssignments).toEqual([
      expect.objectContaining({
        userId: "user-directory-1",
        userEmail: "alice@example.com",
        applicationName: "Pages",
        state: "assigned",
      }),
    ]);

    const released = await runEffect(
      service.releaseVppUsers(request(headers), organizationId, "361309726", {
        users: ["user-directory-1"],
      }),
    );

    expect(released).toMatchObject({ status: "ok", released: 1, failed: 0 });
    expect(db.store.user_vpp_assignment[0]).toMatchObject({ state: "revoked" });
    expect(db.store.vpp_asset[0]).toMatchObject({ availableLicenses: 5, assignedLicenses: 0 });
  });

  it("stores an explicit Apple Account on the directory person with validation", async () => {
    const { db, service, headers } = await makeContext();
    const at = new Date();

    db.store.user.push({
      id: "user-alice",
      organizationId,
      name: "Alice",
      email: "alice@directory.example",
      source: "manual",
      disabled: false,
      externalId: null,
      createdAt: at,
      updatedAt: at,
    });

    const saved = await runEffect(
      service.patchUserAppleAccount(request(headers), organizationId, "user-alice", {
        appleAccount: "alice@managed.example",
      }),
    );

    expect(saved).toEqual({ status: "ok", appleAccount: "alice@managed.example" });
    expect(db.store.user.find((row: { id: string }) => row.id === "user-alice")).toMatchObject({
      appleAccount: "alice@managed.example",
    });

    const cleared = await runEffect(
      service.patchUserAppleAccount(request(headers), organizationId, "user-alice", {
        appleAccount: null,
      }),
    );
    expect(cleared.appleAccount).toBeNull();

    await expect(
      runEffect(
        service.patchUserAppleAccount(request(headers), organizationId, "user-alice", {
          appleAccount: "not-an-address",
        }),
      ),
    ).rejects.toBeInstanceOf(EnterpriseBadRequest);
  });

  it("reports fleet seats, holders and over-allocation for Apps and Books", async () => {
    const { db, service, headers } = await makeContext();
    const at = new Date();

    db.store.user.push(
      {
        id: "user-alice",
        organizationId,
        name: "Alice",
        email: "alice@directory.example",
        appleAccount: "alice@managed.example",
        source: "manual",
        disabled: false,
        externalId: null,
        createdAt: at,
        updatedAt: at,
      },
      {
        id: "user-bob",
        organizationId,
        name: "Bob",
        email: "bob@directory.example",
        appleAccount: null,
        source: "manual",
        disabled: false,
        externalId: null,
        createdAt: at,
        updatedAt: at,
      },
    );

    await runEffect(
      service.uploadVppToken(request(headers), organizationId, { content: vppToken() }),
    );
    await runEffect(service.syncVpp(request(headers), organizationId));

    const assigned = await runEffect(
      service.assignVppUsers(request(headers), organizationId, "361309726", {
        users: ["user-alice"],
      }),
    );

    expect(assigned).toMatchObject({ assigned: 1 });
    expect(db.store.user_vpp_assignment[0]).toMatchObject({
      userId: "user-alice",
      clientUserId: "alice@managed.example",
    });

    // A second active holder in a one-seat pool is exactly the over-allocation
    // the fleet view must surface rather than clamping availability to zero.
    db.store.user_vpp_assignment.push({
      organizationId,
      userId: "user-bob",
      adamId: "361309726",
      clientUserId: "bob@directory.example",
      pricingParam: "STDQ",
      state: "assigned",
      eventId: null,
      lastError: null,
      createdAt: at,
      updatedAt: at,
    });
    db.store.vpp_asset[0]!.totalLicenses = 1;
    db.store.vpp_asset[0]!.assignedLicenses = 2;

    const listed = await runEffect(
      service.listVppFleet(request(headers), organizationId, { holdersLimit: 1 }),
    );

    expect(listed).toMatchObject({
      location: "ORG12345",
      totalLicenses: 1,
      assignedSeats: 2,
      availableSeats: 0,
      overAllocatedSeats: 1,
    });
    expect(listed.assets[0]).toMatchObject({
      adamId: "361309726",
      totalLicenses: 1,
      assignedSeats: 2,
      availableSeats: 0,
      overAllocatedSeats: 1,
    });
    expect(listed.assets[0]).toMatchObject({ userCount: 2, usersTruncated: true });
    expect(listed.assets[0]?.users).toEqual([
      expect.objectContaining({ userId: "user-alice", clientUserId: "alice@managed.example" }),
    ]);
  });

  it("clears group scope when the same person is assigned directly", async () => {
    const { db, service, headers } = await makeContext();
    const at = new Date();

    db.store.user.push({
      id: "user-direct",
      organizationId,
      name: "Alice",
      email: "alice@example.com",
      source: "manual",
      disabled: false,
      externalId: null,
      createdAt: at,
      updatedAt: at,
    });
    db.store.user_group.push({
      id: "group-vpp",
      organizationId,
      name: "VPP",
      description: null,
      source: "manual",
      externalId: null,
      createdAt: at,
      updatedAt: at,
    });
    db.store.user_group_member.push({ groupId: "group-vpp", userId: "user-direct" });

    await runEffect(
      service.uploadVppToken(request(headers), organizationId, { content: vppToken() }),
    );
    await runEffect(service.syncVpp(request(headers), organizationId));

    await runEffect(
      service.assignVppUsers(request(headers), organizationId, "361309726", {
        userGroups: ["group-vpp"],
      }),
    );
    expect(db.store.user_vpp_assignment[0]).toMatchObject({
      scopeGroupIds: ["group-vpp"],
    });

    await runEffect(
      service.assignVppUsers(request(headers), organizationId, "361309726", {
        users: ["user-direct"],
      }),
    );
    expect(db.store.user_vpp_assignment[0]).toMatchObject({ scopeGroupIds: null });
  });

  it("assigns a book licence without queueing an MDM install", async () => {
    const { db, service, headers } = await makeContext();
    const at = new Date();

    db.store.user.push({
      id: "user-directory-1",
      organizationId,
      name: "Alice",
      email: "alice@example.com",
      source: "manual",
      disabled: false,
      externalId: null,
      createdAt: at,
      updatedAt: at,
    });
    db.store.device_user.push({
      organizationId,
      deviceId: "device-1",
      userId: "user-directory-1",
      source: "manual",
      createdAt: at,
    });

    await runEffect(
      service.uploadVppToken(request(headers), organizationId, { content: vppToken() }),
    );
    await runEffect(service.syncVpp(request(headers), organizationId));
    db.store.vpp_asset[0]!.productType = "Book";

    const assigned = await runEffect(
      service.assignVppUsers(request(headers), organizationId, "361309726", {
        users: ["user-directory-1"],
      }),
    );

    expect(assigned).toMatchObject({ status: "ok", assigned: 1, queued: 0, failed: 0 });
    expect(assigned.message).toMatch(/Books app/);
    expect(db.store.device_command).toHaveLength(0);
  });

  it("reports a tenant-wide VPP failure per device instead of aborting the install", async () => {
    const { db, service, headers } = await makeContext();
    const at = new Date();
    const encryptedToken = await sealVppToken(authSecret, {
      contentToken: "vpp-org-token",
      tokenId: "vpp-org-token",
      orgName: "ORG12345",
      expiresAt: new Date("2000-01-01T00:00:00.000Z"),
    });

    db.store.vpp_token.push({
      organizationId,
      encryptedToken,
      tokenExpiry: new Date("2000-01-01T00:00:00.000Z"),
      appleOrgId: "ORG12345",
      status: "active",
      lastSyncedAt: at,
      lastError: null,
      createdAt: at,
      updatedAt: at,
    });
    db.store.vpp_asset.push({
      organizationId,
      adamId: "361309726",
      name: "Pages",
      bundleId: "com.apple.Pages",
      totalLicenses: 5,
      availableLicenses: 5,
      assignedLicenses: 0,
      retiredLicenses: 0,
      pricingParam: "STDQ",
      deviceAssignable: true,
      revocable: true,
      productType: null,
      supportedPlatforms: null,
      lastSyncedAt: at,
      createdAt: at,
      updatedAt: at,
    });

    const result = await runEffect(
      service.installApplication(request(headers), organizationId, "app-1"),
    );

    expect(result).toMatchObject({ status: "ok", queued: 0, skipped: 1 });
    expect(result.message).toMatch(/token has expired/);
    expect(db.store.device_command).toHaveLength(0);

    const assetResult = await runEffect(
      service.installVppAsset(request(headers), organizationId, "361309726", {
        devices: ["device-1"],
      }),
    );

    expect(assetResult).toMatchObject({ status: "ok", assigned: 0, failed: 1 });
    expect(assetResult.message).toMatch(/token has expired/);
    expect(
      db.store.audit_log.find((row: any) => row.action === "vpp.install_queued")?.metadata,
    ).toMatchObject({ failureReason: expect.stringMatching(/token has expired/) });
  });

  it("queues an InstallEnterpriseApplication for an uploaded Apple package", async () => {
    const { db, service, headers } = await makeContext();
    const now = new Date();

    db.store.application.push({
      id: "app-upload",
      organizationId,
      name: "Office",
      platform: "apple",
      bundleId: "com.microsoft.Office",
      version: "16.0",
      source: "upload",
      fileName: "Office.pkg",
      contentType: "application/vnd.apple.installer+xml",
      size: 4,
      sha256: "a".repeat(64),
      r2Key: "a/org-1/app-upload/sha",
      createdAt: now,
      updatedAt: now,
    });
    db.store.application_device.push({ deviceId: "device-1", applicationId: "app-upload" });

    const result = await runEffect(
      service.installApplication(request(headers), organizationId, "app-upload"),
    );

    expect(result).toMatchObject({ status: "ok", queued: 1, skipped: 0 });
    expect(db.store.device_command[0]).toMatchObject({
      requestType: "InstallEnterpriseApplication",
      deviceId: "device-1",
    });

    // SAFETY: the queued payload is produced by this test's install path and
    // the assertions verify the manifest keys it wrote.
    const payload = db.store.device_command[0]!.payload;
    expect(payload.Manifest.items[0].metadata["bundle-identifier"]).toBe("com.microsoft.Office");
    expect(payload.Manifest.items[0].assets[0].sha256).toBe("a".repeat(64));
    expect(payload.Manifest.items[0].assets[0].url).toContain(
      "/mdm/apple/assets/app.app-upload?token=",
    );
  });

  it("selects the installer that matches the device OS version", async () => {
    const { db, service, headers } = await makeContext();
    const now = new Date();

    const installers = [
      {
        id: "installer-14",
        organizationId,
        applicationId: "app-versioned",
        platform: "apple",
        source: "manifest",
        bundleId: "com.example.app",
        version: "2.0",
        manifestUrl: "https://example.com/14.plist",
        storeId: null,
        fileName: null,
        contentType: null,
        size: null,
        sha256: null,
        r2Key: null,
        minOsVersion: "14.0",
        requiredCapability: null,
        priority: 0,
        createdAt: now,
        updatedAt: now,
      },
      {
        id: "installer-15",
        organizationId,
        applicationId: "app-versioned",
        platform: "apple",
        source: "manifest",
        bundleId: "com.example.app",
        version: "3.0",
        manifestUrl: "https://example.com/15.plist",
        storeId: null,
        fileName: null,
        contentType: null,
        size: null,
        sha256: null,
        r2Key: null,
        minOsVersion: "15.0",
        requiredCapability: null,
        priority: 10,
        createdAt: now,
        updatedAt: now,
      },
    ];

    db.store.application.push({
      id: "app-versioned",
      organizationId,
      name: "Versioned",
      platform: "apple",
      source: "manifest",
      bundleId: "com.example.app",
      version: "2.0",
      manifestUrl: "https://example.com/14.plist",
      storeId: null,
      fileName: null,
      contentType: null,
      size: null,
      sha256: null,
      r2Key: null,
      notes: null,
      createdAt: now,
      updatedAt: now,
    });
    db.store.application_device.push({
      deviceId: "device-1",
      applicationId: "app-versioned",
    });
    db.store.application_installer.push(...installers);

    const first = await runEffect(
      service.installApplication(request(headers), organizationId, "app-versioned"),
    );

    expect(first).toMatchObject({ queued: 1, skipped: 0 });
    expect(db.store.device_command[0]!.payload.ManifestURL).toBe("https://example.com/14.plist");

    db.store.device[0]!.osVersion = "15.4";

    const second = await runEffect(
      service.installApplication(request(headers), organizationId, "app-versioned"),
    );

    expect(second).toMatchObject({ queued: 1, skipped: 0 });
    expect(db.store.device_command.at(-1)!.payload.ManifestURL).toBe(
      "https://example.com/15.plist",
    );
  });

  it("queues an InstallApplication with a generated OTA manifest for an uploaded .ipa", async () => {
    const { db, service, headers } = await makeContext();
    const now = new Date();

    db.store.device.push({
      id: "iphone-1",
      organizationId,
      proto: "apple",
      status: "enrolled",
      name: "iPhone",
      serial: "IPHONE-1",
      osEdition: "iOS",
      osVersion: "17.0",
      enrolledAt: now,
      lastSeenAt: now,
    });
    db.store.application.push({
      id: "app-ipa",
      organizationId,
      name: "Internal iOS",
      platform: "apple",
      bundleId: "com.example.internal",
      version: "1.0",
      source: "upload",
      fileName: "Internal.ipa",
      contentType: "application/octet-stream",
      sha256: "b".repeat(64),
      r2Key: "a/org-1/app-ipa/sha",
      createdAt: now,
      updatedAt: now,
    });
    db.store.application_device.push({ deviceId: "iphone-1", applicationId: "app-ipa" });

    const result = await runEffect(
      service.installApplication(request(headers), organizationId, "app-ipa"),
    );

    expect(result).toMatchObject({ queued: 1, skipped: 0 });
    expect(db.store.device_command[0]).toMatchObject({
      requestType: "InstallApplication",
      deviceId: "iphone-1",
    });

    // SAFETY: the .ipa install path builds this exact payload shape.
    const payload = db.store.device_command[0]!.payload;
    expect(payload.InstallAsManaged).toBe(true);
    expect(payload.ManagementFlags).toBe(1);
    expect(payload.ManifestURL).toContain("/mdm/apple/manifests/app.app-ipa?token=");
    expect(payload.ManifestURL).not.toContain("/mdm/apple/assets/");
  });

  it("refuses an uploaded .ipa on an Apple User Enrollment device", async () => {
    const { db, service, headers } = await makeContext();
    const now = new Date();

    db.store.device.push({
      id: "byod-1",
      organizationId,
      proto: "apple",
      status: "enrolled",
      name: "BYOD iPhone",
      serial: "BYOD-1",
      osEdition: "iOS",
      osVersion: "17.0",
      enrolledAt: now,
      lastSeenAt: now,
    });
    db.store.device_apple.push({ deviceId: "byod-1", enrollmentMode: "user" });
    db.store.application.push({
      id: "app-ipa-byod",
      organizationId,
      name: "Internal iOS",
      platform: "apple",
      bundleId: "com.example.internal",
      version: "1.0",
      source: "upload",
      fileName: "Internal.ipa",
      contentType: "application/octet-stream",
      sha256: "f".repeat(64),
      r2Key: "a/org-1/app-ipa-byod/sha",
      createdAt: now,
      updatedAt: now,
    });
    db.store.application_device.push({ deviceId: "byod-1", applicationId: "app-ipa-byod" });

    const result = await runEffect(
      service.installApplication(request(headers), organizationId, "app-ipa-byod"),
    );

    expect(result).toMatchObject({ queued: 0, skipped: 1 });
    expect(result.message).toContain("User Enrollment");
    expect(db.store.device_command).toHaveLength(0);
  });

  it("does not send an uploaded .ipa to a Mac", async () => {
    const { db, service, headers } = await makeContext();
    const now = new Date();

    db.store.application.push({
      id: "app-ipa-mac",
      organizationId,
      name: "Internal iOS",
      platform: "apple",
      bundleId: "com.example.internal",
      version: "1.0",
      source: "upload",
      fileName: "Internal.ipa",
      contentType: "application/octet-stream",
      sha256: "d".repeat(64),
      r2Key: "a/org-1/app-ipa-mac/sha",
      createdAt: now,
      updatedAt: now,
    });
    db.store.application_device.push({ deviceId: "device-1", applicationId: "app-ipa-mac" });

    const result = await runEffect(
      service.installApplication(request(headers), organizationId, "app-ipa-mac"),
    );

    expect(result).toMatchObject({ queued: 0, skipped: 1 });
    expect(result.message).toContain("iOS and iPadOS only");
    expect(db.store.device_command).toHaveLength(0);
  });

  it("does not queue an uploaded .pkg for an iPhone", async () => {
    const { db, service, headers } = await makeContext();
    const now = new Date();

    db.store.device.push({
      id: "iphone-1",
      organizationId,
      proto: "apple",
      status: "enrolled",
      name: "iPhone",
      serial: "IPHONE-1",
      osEdition: "iOS",
      osVersion: "17.0",
      enrolledAt: now,
      lastSeenAt: now,
    });
    db.store.application.push({
      id: "app-pkg-ios",
      organizationId,
      name: "Office",
      platform: "apple",
      bundleId: "com.microsoft.Office",
      version: "16.0",
      source: "upload",
      fileName: "Office.pkg",
      contentType: "application/vnd.apple.installer+xml",
      sha256: "c".repeat(64),
      r2Key: "a/org-1/app-pkg-ios/sha",
      createdAt: now,
      updatedAt: now,
    });
    db.store.application_device.push({ deviceId: "iphone-1", applicationId: "app-pkg-ios" });

    const result = await runEffect(
      service.installApplication(request(headers), organizationId, "app-pkg-ios"),
    );

    expect(result).toMatchObject({ queued: 0, skipped: 1 });
    expect(result.message).toContain("macOS only");
    expect(db.store.device_command).toHaveLength(0);
  });

  it("queues an MSI Exec for a Windows application", async () => {
    const { db, service, headers } = await makeContext();
    const now = new Date();

    db.store.device.push({
      id: "win-1",
      organizationId,
      proto: "win",
      status: "enrolled",
      name: "PC 1",
      serial: "WIN-SERIAL",
      enrolledAt: now,
      lastSeenAt: now,
    });
    db.store.application.push({
      id: "win-app",
      organizationId,
      name: "Chrome",
      platform: "win",
      bundleId: "8A69D345-D564-463C-AFF1-A69D9E530F96",
      version: "120.0",
      source: "manifest",
      manifestUrl: "https://cdn.example.test/chrome.msi",
      fileName: "chrome.msi",
      sha256: "c".repeat(64),
      createdAt: now,
      updatedAt: now,
    });
    db.store.application_device.push({ deviceId: "win-1", applicationId: "win-app" });

    const result = await runEffect(
      service.installApplication(request(headers), organizationId, "win-app"),
    );

    expect(result).toMatchObject({ status: "ok", queued: 1, skipped: 0 });
    const command = db.store.device_command[0]!;
    expect(command).toMatchObject({ requestType: "InstallApplication", deviceId: "win-1" });

    // SAFETY: the InstallApplication payload for a Windows MSI is constructed
    // by windowsMsiInstallPayload, which always returns these fields.
    const payload = command.payload;
    expect(payload.kind).toBe("Exec");
    expect(payload.format).toBe("xml");
    expect(payload.locURI).toContain(encodeURIComponent("{8A69D345-D564-463C-AFF1-A69D9E530F96}"));
    expect(payload.data).toContain("<ContentURL>https://cdn.example.test/chrome.msi</ContentURL>");
  });

  it("reports a Windows .exe instead of queueing an MSI install", async () => {
    const { db, service, headers } = await makeContext();
    const now = new Date();

    db.store.device.push({
      id: "win-1",
      organizationId,
      proto: "win",
      status: "enrolled",
      name: "PC 1",
      serial: "WIN-SERIAL",
      enrolledAt: now,
      lastSeenAt: now,
    });
    db.store.application.push({
      id: "win-exe",
      organizationId,
      name: "Tool",
      platform: "win",
      bundleId: "{8A69D345-D564-463C-AFF1-A69D9E530F96}",
      source: "manifest",
      manifestUrl: "https://cdn.example.test/tool.exe",
      fileName: "tool.exe",
      createdAt: now,
      updatedAt: now,
    });
    db.store.application_device.push({ deviceId: "win-1", applicationId: "win-exe" });

    const result = await runEffect(
      service.installApplication(request(headers), organizationId, "win-exe"),
    );

    expect(result).toMatchObject({ queued: 0 });
    expect(result.message).toContain("install command");
    expect(db.store.device_command).toHaveLength(0);
  });

  it("validates Windows package fields before saving", async () => {
    const { service, headers } = await makeContext();

    await expect(
      runEffect(
        service.createApplication(request(headers), organizationId, {
          name: "Win32",
          installers: [
            {
              platform: "win",
              source: "upload",
              bundleId: "Vendor.Tool",
              windowsKind: "win32",
            },
          ],
        }),
      ),
    ).rejects.toMatchObject({ message: expect.stringContaining("install command") });

    await expect(
      runEffect(
        service.createApplication(request(headers), organizationId, {
          name: "MSIX",
          installers: [
            {
              platform: "win",
              source: "manifest",
              bundleId: "not-a-package-family-name",
              manifestUrl: "https://cdn.example.test/App.msix",
              windowsKind: "msix",
            },
          ],
        }),
      ),
    ).rejects.toMatchObject({ message: expect.stringContaining("Package Family Name") });

    await expect(
      runEffect(
        service.createApplication(request(headers), organizationId, {
          name: "Win32 incomplete",
          installers: [
            {
              platform: "win",
              source: "upload",
              bundleId: "Vendor.Tool",
              windowsKind: "win32",
              installCommand: "setup.exe /silent",
            },
          ],
        }),
      ),
    ).rejects.toMatchObject({ message: expect.stringContaining("detection rule") });
  });

  it("refuses a per-user Win32 installer", async () => {
    const { service, headers } = await makeContext();

    await expect(
      runEffect(
        service.createApplication(request(headers), organizationId, {
          name: "Win32 user",
          installers: [
            {
              platform: "win",
              source: "upload",
              bundleId: "Vendor.Tool",
              windowsKind: "win32",
              installCommand: "setup.exe /silent",
              installContext: "user",
              detectionRules: [
                { type: "file", path: String.raw`C:\Program Files\Vendor\tool.exe` },
              ],
            },
          ],
        }),
      ),
    ).rejects.toMatchObject({ message: expect.stringContaining("SYSTEM only") });
  });

  it("stores Win32 commands, detection rules and return codes", async () => {
    const { db, service, headers } = await makeContext();

    const created = await runEffect(
      service.createApplication(request(headers), organizationId, {
        name: "Win32",
        installers: [
          {
            platform: "win",
            source: "upload",
            bundleId: "Vendor.Tool",
            windowsKind: "win32",
            installCommand: "setup.exe /silent",
            uninstallCommand: "setup.exe /uninstall /silent",
            detectionRules: [
              { type: "file", path: String.raw`C:\Program Files\Vendor\tool.exe` },
              { type: "msi", productCode: "8A69D345-D564-463C-AFF1-A69D9E530F96" },
            ],
            successReturnCodes: [0, 3010, 1641],
          },
        ],
      }),
    );

    expect(db.store.application_installer[0]).toMatchObject({
      applicationId: created.id,
      windowsKind: "win32",
      installCommand: "setup.exe /silent",
      uninstallCommand: "setup.exe /uninstall /silent",
      successReturnCodes: [0, 3010, 1641],
      detectionRules: [
        { type: "file", path: String.raw`C:\Program Files\Vendor\tool.exe` },
        { type: "msi", productCode: "8A69D345-D564-463C-AFF1-A69D9E530F96" },
      ],
    });
  });

  it("queues Add and HostedInstall for an MSIX package", async () => {
    const { db, service, headers } = await makeContext();
    const now = new Date();
    const packageFamilyName = "Contoso.App_8wekyb3d8bbwe";

    db.store.device.push({
      id: "win-1",
      organizationId,
      proto: "win",
      status: "enrolled",
      name: "PC 1",
      serial: "WIN-1",
      enrolledAt: now,
      lastSeenAt: now,
    });
    db.store.application.push({
      id: "win-msix",
      organizationId,
      name: "Contoso",
      platform: "win",
      bundleId: packageFamilyName,
      version: "1.0.0",
      source: "manifest",
      manifestUrl: "https://cdn.example.test/Contoso.msix",
      createdAt: now,
      updatedAt: now,
    });
    db.store.application_installer.push({
      id: "installer-msix",
      organizationId,
      applicationId: "win-msix",
      platform: "win",
      source: "manifest",
      bundleId: packageFamilyName,
      version: "1.0.0",
      manifestUrl: "https://cdn.example.test/Contoso.msix",
      windowsKind: "msix",
      installContext: "system",
      dependencies: ["https://cdn.example.test/Framework.msix"],
      priority: 0,
      createdAt: now,
      updatedAt: now,
    });
    db.store.application_device.push({ deviceId: "win-1", applicationId: "win-msix" });

    const result = await runEffect(
      service.installApplication(request(headers), organizationId, "win-msix"),
    );

    expect(result).toMatchObject({ queued: 1, skipped: 0 });

    const add = db.store.device_command.find(
      (row: any) => row.requestType === "WindowsAddApplication",
    );
    const install = db.store.device_command.find(
      (row: any) => row.requestType === "InstallApplication",
    );

    expect(add?.payload.kind).toBe("Add");
    expect(add?.payload.locURI).toContain(packageFamilyName);
    expect(install?.payload.kind).toBe("Exec");
    expect(install?.payload.locURI).toMatch(/\/HostedInstall$/);
    expect(install?.payload.data).toContain("Framework.msix");
  });

  it("queues StoreInstall for a Microsoft Store package family name", async () => {
    const { db, service, headers } = await makeContext();
    const now = new Date();
    const packageFamilyName = "Microsoft.WindowsCalculator_8wekyb3d8bbwe";

    db.store.device.push({
      id: "win-1",
      organizationId,
      proto: "win",
      status: "enrolled",
      name: "PC 1",
      serial: "WIN-1",
      enrolledAt: now,
      lastSeenAt: now,
    });
    db.store.application.push({
      id: "win-store",
      organizationId,
      name: "Calculator",
      platform: "win",
      bundleId: packageFamilyName,
      storeId: "9WZDNCRFHVN5",
      version: null,
      source: "store",
      createdAt: now,
      updatedAt: now,
    });
    db.store.application_installer.push({
      id: "installer-store",
      organizationId,
      applicationId: "win-store",
      platform: "win",
      source: "store",
      bundleId: packageFamilyName,
      storeId: "9WZDNCRFHVN5",
      windowsKind: "store",
      installContext: "system",
      priority: 0,
      createdAt: now,
      updatedAt: now,
    });
    db.store.application_device.push({ deviceId: "win-1", applicationId: "win-store" });

    const result = await runEffect(
      service.installApplication(request(headers), organizationId, "win-store"),
    );

    expect(result).toMatchObject({ queued: 1, skipped: 0 });
    const command = db.store.device_command[0]!;
    expect(command.payload.kind).toBe("Exec");
    expect(command.payload.locURI).toBe(
      "./Device/Vendor/MSFT/EnterpriseModernAppManagement/AppInstallation/" +
        packageFamilyName +
        "/StoreInstall",
    );
  });

  it("queues a Win32 package for the mattraxd agent", async () => {
    const { db, service, headers } = await makeContext();
    const now = new Date();
    const sha256 = "ab".repeat(32);

    db.store.device.push({
      id: "win-1",
      organizationId,
      proto: "win",
      status: "enrolled",
      name: "PC 1",
      serial: "WIN-1",
      capabilities: ["mattraxd"],
      enrolledAt: now,
      lastSeenAt: now,
    });
    db.store.application.push({
      id: "win-win32",
      organizationId,
      name: "Vendor Tool",
      platform: "win",
      bundleId: "Vendor.Tool",
      version: "3.0",
      source: "manifest",
      manifestUrl: "https://cdn.example.test/tool.exe",
      createdAt: now,
      updatedAt: now,
    });
    db.store.application_installer.push({
      id: "installer-win32",
      organizationId,
      applicationId: "win-win32",
      platform: "win",
      source: "manifest",
      bundleId: "Vendor.Tool",
      manifestUrl: "https://cdn.example.test/tool.exe",
      sha256,
      windowsKind: "win32",
      installCommand: "setup.exe /silent",
      uninstallCommand: "setup.exe /uninstall /silent",
      installContext: "system",
      detectionRules: [{ type: "file", path: String.raw`C:\Program Files\Vendor\tool.exe` }],
      successReturnCodes: [0, 3010],
      priority: 0,
      createdAt: now,
      updatedAt: now,
    });
    db.store.application_device.push({ deviceId: "win-1", applicationId: "win-win32" });

    const result = await runEffect(
      service.installApplication(request(headers), organizationId, "win-win32"),
    );

    expect(result).toMatchObject({ queued: 1, skipped: 0 });

    const command = db.store.device_command[0]!;
    expect(command.requestType).toBe("WindowsWin32Install");
    expect(command.payload).toMatchObject({
      kind: "install",
      applicationId: "win-win32",
      installerId: "installer-win32",
      bundleId: "Vendor.Tool",
      url: "https://cdn.example.test/tool.exe",
      sha256,
      command: "setup.exe /silent",
      context: "system",
      successExitCodes: [0, 3010],
      rebootExitCodes: [3010],
    });
    expect(command.payload.detectionRules).toEqual([
      { type: "file", path: String.raw`C:\Program Files\Vendor\tool.exe` },
    ]);
    // A queued Win32 command is only an attempt; provenance is written when
    // the agent reports a verified install.
    expect(db.store.application_install).toHaveLength(0);
  });

  it("serves an uploaded Win32 package through a signed device URL", async () => {
    const { db, service, headers } = await makeContext();
    const now = new Date();

    db.store.device.push({
      id: "win-1",
      organizationId,
      proto: "win",
      status: "enrolled",
      name: "PC 1",
      serial: "WIN-1",
      capabilities: ["mattraxd"],
      enrolledAt: now,
      lastSeenAt: now,
    });
    db.store.application.push({
      id: "win-win32",
      organizationId,
      name: "Vendor Tool",
      platform: "win",
      bundleId: "Vendor.Tool",
      version: "3.0",
      source: "upload",
      createdAt: now,
      updatedAt: now,
    });
    db.store.application_installer.push({
      id: "installer-win32",
      organizationId,
      applicationId: "win-win32",
      platform: "win",
      source: "upload",
      bundleId: "Vendor.Tool",
      fileName: "tool.exe",
      sha256: "ab".repeat(32),
      r2Key: "tenants/org-1/applications/installer-win32/tool.exe",
      windowsKind: "win32",
      installCommand: "tool.exe /S",
      installContext: "system",
      detectionRules: [{ type: "file", path: String.raw`C:\Program Files\Vendor\tool.exe` }],
      successReturnCodes: [0],
      priority: 0,
      createdAt: now,
      updatedAt: now,
    });
    db.store.application_device.push({ deviceId: "win-1", applicationId: "win-win32" });

    const result = await runEffect(
      service.installApplication(request(headers), organizationId, "win-win32"),
    );

    expect(result).toMatchObject({ queued: 1, skipped: 0 });
    const url: string = db.store.device_command[0]!.payload.url;
    expect(url).toContain("https://enterprise.test/mdm/apple/assets/");
    expect(url).toContain("token=");
  });

  it("does not queue Win32 work for a device without the agent capability", async () => {
    const { db, service, headers } = await makeContext();
    const now = new Date();

    db.store.device.push({
      id: "win-1",
      organizationId,
      proto: "win",
      status: "enrolled",
      name: "PC 1",
      serial: "WIN-1",
      enrolledAt: now,
      lastSeenAt: now,
    });
    db.store.application.push({
      id: "win-win32",
      organizationId,
      name: "Vendor Tool",
      platform: "win",
      bundleId: "Vendor.Tool",
      version: "3.0",
      source: "manifest",
      manifestUrl: "https://cdn.example.test/tool.exe",
      createdAt: now,
      updatedAt: now,
    });
    db.store.application_installer.push({
      id: "installer-win32",
      organizationId,
      applicationId: "win-win32",
      platform: "win",
      source: "manifest",
      bundleId: "Vendor.Tool",
      manifestUrl: "https://cdn.example.test/tool.exe",
      sha256: "ab".repeat(32),
      windowsKind: "win32",
      installCommand: "setup.exe /silent",
      uninstallCommand: "setup.exe /uninstall /silent",
      installContext: "system",
      detectionRules: [{ type: "file", path: String.raw`C:\Program Files\Vendor\tool.exe` }],
      successReturnCodes: [0, 3010],
      priority: 0,
      createdAt: now,
      updatedAt: now,
    });
    db.store.application_device.push({ deviceId: "win-1", applicationId: "win-win32" });

    const result = await runEffect(
      service.installApplication(request(headers), organizationId, "win-win32"),
    );

    expect(result).toMatchObject({ queued: 0, skipped: 1 });
    expect(result.message).toContain("mattraxd");
    expect(db.store.device_command).toHaveLength(0);
  });

  it("does not claim Android success when Android Management is not configured", async () => {
    const { db, service, headers } = await makeContext();
    const now = new Date();

    db.store.device.push({
      id: "android-1",
      organizationId,
      proto: "android",
      status: "enrolled",
      name: "Pixel",
      serial: "ANDROID-1",
      enrolledAt: now,
      lastSeenAt: now,
    });
    db.store.application.push({
      id: "android-app",
      organizationId,
      name: "Gmail",
      platform: "android",
      bundleId: "com.google.android.gm",
      source: "store",
      createdAt: now,
      updatedAt: now,
    });
    db.store.application_device.push({ deviceId: "android-1", applicationId: "android-app" });

    const result = await runEffect(
      service.installApplication(request(headers), organizationId, "android-app"),
    );

    expect(result).toMatchObject({ queued: 0 });
    expect(result.message).toContain("not configured");
    expect(db.store.device_command).toHaveLength(0);
  });

  it("reports Apple applications that have no file or bundle id", async () => {
    const { db, service, headers } = await makeContext();
    const now = new Date();

    db.store.application.push({
      id: "app-empty",
      organizationId,
      name: "Empty",
      platform: "apple",
      source: "upload",
      createdAt: now,
      updatedAt: now,
    });
    db.store.application_device.push({ deviceId: "device-1", applicationId: "app-empty" });

    const result = await runEffect(
      service.installApplication(request(headers), organizationId, "app-empty"),
    );

    expect(result).toMatchObject({ queued: 0 });
    expect(result.message).toContain("Upload the installer");
    expect(db.store.device_command).toHaveLength(0);
  });

  it("serves a short-lived, single-use Apple Watch profile and re-checks every gate", async () => {
    const setupWatch = async (overrides: {
      watchEnabled?: boolean;
      abm?: boolean;
      model?: string;
      osVersion?: string | null;
      enrollmentMode?: "device" | "user";
    } = {}) => {
      const context = await makeContext();
      const at = new Date();

      Object.assign(context.db.store.organization[0]!, {
        appleWatchEnrollmentEnabled: overrides.watchEnabled ?? true,
      });
      Object.assign(context.db.store.device[0]!, {
        model: overrides.model ?? "iPhone16,1",
        osEdition: "iOS",
        osVersion: overrides.osVersion === undefined ? "18.0" : overrides.osVersion,
        status: "enrolled",
      });
      context.db.store.device_apple.push({
        deviceId: "device-1",
        enrollmentMode: overrides.enrollmentMode ?? "device",
        declarationMode: "ddm",
      });

      if (overrides.abm !== false)
        context.db.store.apple_business_manager.push({
          organizationId,
          credentialType: "abm_api",
          encryptedToken: "sealed",
          status: "active",
          createdAt: at,
          updatedAt: at,
        });

      return context;
    };

    const tokenFor = (deviceId = "device-1", expiresAt = Math.floor(Date.now() / 1000) + 600) =>
      signAppleWatchProfileToken(authSecret, { deviceId, expiresAt });

    const first = await setupWatch();
    const token = await tokenFor();
    const profile = await runEffect(first.service.getAppleWatchEnrollmentProfile(token));
    expect(profile.profile.byteLength).toBeGreaterThan(0);
    expect(profile.filename).toContain("mobileconfig");
    expect(appleEnrollmentProfileResponse(profile).headers["cache-control"]).toBe("no-store");

    await expect(
      runEffect(first.service.getAppleWatchEnrollmentProfile(token)),
    ).rejects.toBeInstanceOf(EnterpriseForbidden);

    const concurrent = await setupWatch();
    const concurrentToken = await tokenFor();
    const outcomes = await Promise.allSettled([
      runEffect(concurrent.service.getAppleWatchEnrollmentProfile(concurrentToken)),
      runEffect(concurrent.service.getAppleWatchEnrollmentProfile(concurrentToken)),
    ]);
    expect(outcomes.filter((outcome) => outcome.status === "fulfilled")).toHaveLength(1);
    expect(
      outcomes.filter(
        (outcome) =>
          outcome.status === "rejected" && outcome.reason instanceof EnterpriseForbidden,
      ),
    ).toHaveLength(1);

    const rotated = await setupWatch();
    const tokenB = await tokenFor(
      "device-1",
      Math.floor(Date.now() / 1000) + 3600,
    );
    const tokenC = await tokenFor(
      "device-1",
      Math.floor(Date.now() / 1000) + 7200,
    );
    await runEffect(rotated.service.getAppleWatchEnrollmentProfile(tokenB));
    await runEffect(rotated.service.getAppleWatchEnrollmentProfile(tokenC));
    await expect(
      runEffect(rotated.service.getAppleWatchEnrollmentProfile(tokenB)),
    ).rejects.toBeInstanceOf(EnterpriseForbidden);

    const expired = await setupWatch();
    await expect(
      runEffect(
        expired.service.getAppleWatchEnrollmentProfile(
          await tokenFor("device-1", Math.floor(Date.now() / 1000) - 1),
        ),
      ),
    ).rejects.toBeInstanceOf(EnterpriseNotFound);

    const wrongSecret = await setupWatch();
    const forged = await signAppleWatchProfileToken("a-different-secret", {
      deviceId: "device-1",
      expiresAt: Math.floor(Date.now() / 1000) + 600,
    });
    await expect(
      runEffect(wrongSecret.service.getAppleWatchEnrollmentProfile(forged)),
    ).rejects.toBeInstanceOf(EnterpriseNotFound);

    const tampered = token.slice(0, -1) + (token.endsWith("A") ? "B" : "A");
    const tamperedContext = await setupWatch();
    await expect(
      runEffect(tamperedContext.service.getAppleWatchEnrollmentProfile(tampered)),
    ).rejects.toBeInstanceOf(EnterpriseNotFound);

    for (const [overrides, error] of [
      [{ watchEnabled: false }, EnterpriseForbidden],
      [{ abm: false }, EnterpriseForbidden],
      [{ model: "iPad14,1" }, EnterpriseNotFound],
      [{ osVersion: null }, EnterpriseNotFound],
      [{ osVersion: "16.7" }, EnterpriseNotFound],
      [{ enrollmentMode: "user" }, EnterpriseForbidden],
    ] as const) {
      const context = await setupWatch(overrides);
      await expect(
        runEffect(context.service.getAppleWatchEnrollmentProfile(await tokenFor())),
      ).rejects.toBeInstanceOf(error);
    }
  });

  it("fails VPP installs closed when the token is inactive and reports no licence", async () => {
    const { db, service, headers } = await makeContext();
    const now = new Date();
    db.store.vpp_token.push({
      organizationId,
      encryptedToken: "sealed",
      status: "error",
      createdAt: now,
      updatedAt: now,
    });
    await expect(
      runEffect(service.installApplication(request(headers), organizationId, "app-1")),
    ).rejects.toBeInstanceOf(EnterpriseBadRequest);
  });
});

describe("Apple School Manager API flow", () => {
  const rosterCredential = JSON.stringify({
    clientId: "roster-client",
    clientSecret: "roster-secret",
    refreshToken: "roster-refresh",
    orgId: "asm-org-1",
    orgName: "Acme School",
  });

  it("separates the API and Roster credentials, syncs devices and maps the roster", async () => {
    const { db, service, headers } = await makeContext();

    const api = await runEffect(
      service.uploadAsmApiCredential(request(headers), organizationId, {
        content: JSON.stringify({
          ...(await credentialJson()),
          orgId: "asm-org-1",
          orgName: "Acme School",
        }),
      }),
    );

    expect(api).toMatchObject({
      configured: true,
      apiConfigured: true,
      rosterConfigured: false,
      status: "active",
      rosterStatus: "unconfigured",
      appleOrgId: "asm-org-1",
    });

    const devices = await runEffect(service.syncAsmDevices(request(headers), organizationId));
    expect(devices).toMatchObject({ devices: 1, assigned: 1, unassigned: 0 });
    expect(db.store.asm_device[0]).toMatchObject({
      organizationId,
      serial: "SERIAL-1",
      deviceId: "device-1",
    });
    // The ABM inventory is untouched by an ASM sync.
    expect(db.store.abm_device).toHaveLength(0);

    const assigned = await runEffect(
      service.assignAsmDevice(request(headers), organizationId, "SERIAL-1"),
    );
    expect(assigned).toMatchObject({ status: "ok", mdmServerId: "mdm-server-1" });

    const link = await runEffect(
      service.getAsmDeviceProfileUrl(request(headers), organizationId, "SERIAL-1"),
    );
    expect(link.url).toContain("/api/v1/abm/ade/");

    const roster = await runEffect(
      service.uploadAsmRosterCredential(request(headers), organizationId, {
        content: rosterCredential,
      }),
    );
    expect(roster).toMatchObject({
      rosterConfigured: true,
      rosterStatus: "active",
      rosterOrgId: "asm-org-1",
    });

    const synced = await runEffect(service.syncAsmRoster(request(headers), organizationId));
    expect(synced).toMatchObject({ users: 1, classes: 1, changedUsers: 1 });

    expect(db.store.user.find((user: any) => user.email === "ada@acme.test")).toMatchObject({
      source: "asm",
      externalId: "asm-user-1",
    });
    expect(
      db.store.user_group.find((group: any) => group.externalId === "asm-class-1"),
    ).toMatchObject({ source: "asm", name: "Maths" });

    const info = await runEffect(service.getAppleSchoolManager(request(headers), organizationId));
    expect(info).toMatchObject({
      deviceCount: 1,
      assignedCount: 1,
      rosterCounts: { users: 1, classes: 1 },
    });

    const education = await runEffect(
      service.updateAsmEducationSettings(request(headers), organizationId, {
        enabled: true,
        sharedIpad: {
          maximumUsers: 20,
          temporarySessionOnly: false,
          temporarySessionTimeoutSeconds: 3600,
          guestSessionAllowed: false,
          allowIcloud: false,
        },
      }),
    );
    expect(education).toMatchObject({
      educationEnabled: true,
      sharedIpadSettings: { maximumUsers: 20, temporarySessionOnly: false },
    });

    const actions = db.store.audit_log.map((entry: any) => entry.action);
    expect(actions).toEqual(
      expect.arrayContaining([
        "asm.api_credential_uploaded",
        "asm.devices_synced",
        "asm.device_assigned",
        "asm.profile_url_created",
        "asm.roster_credential_uploaded",
        "asm.roster_synced",
        "asm.education_settings_updated",
      ]),
    );
  });

  it("scopes ASM reads and writes to the tenant and validates Shared iPad limits", async () => {
    const { service, headers } = await makeContext();

    await expect(
      runEffect(service.getAsmDevice(request(headers), otherOrganizationId, "SERIAL-1")),
    ).rejects.toBeInstanceOf(EnterpriseNotFound);
    await expect(
      runEffect(service.syncAsmDevices(request(headers), otherOrganizationId)),
    ).rejects.toBeInstanceOf(EnterpriseNotConfigured);

    await runEffect(
      service.uploadAsmApiCredential(request(headers), organizationId, {
        content: JSON.stringify(await credentialJson()),
      }),
    );

    await expect(
      runEffect(
        service.updateAsmEducationSettings(request(headers), organizationId, {
          enabled: true,
          sharedIpad: { maximumUsers: 0 },
        }),
      ),
    ).rejects.toBeInstanceOf(EnterpriseBadRequest);
  });
});
