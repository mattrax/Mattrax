import { Effect } from "effect";
import { describe, expect, it } from "vitest";
import { exportPrivateKeyJwk, generateCaKeyPair, sealSecret } from "@mattrax/crypto";
import { makeApnsService } from "@mattrax/apns";
import { permissionForMethod } from "@mattrax/enterprise-identity";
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
const authSecret = "atomic-saves-test-secret";
const headers = { cookie: "mattrax_session=test" };

type Context = Awaited<ReturnType<typeof makeContext>>;

const makeContext = async () => {
  const db = makeDb();
  const now = new Date();

  db.store.account.push({
    id: "user-1",
    name: "Owner",
    email: "owner@example.com",
    emailVerified: true,
    image: null,
    createdAt: now,
    updatedAt: now,
  });

  const pushes: Array<{ pushToken: string }> = [];

  const apns = makeApnsService({
    name: "fake",
    available: true,
    push: (input) =>
      Effect.sync(() => {
        pushes.push(input);
      }),
  });

  const auth = {
    requireUser: (input: any) => {
      const inputHeaders =
        input instanceof Request ? Object.fromEntries(input.headers) : input.headers;

      return inputHeaders.cookie
        ? Effect.succeed({
            user: db.store.account[0],
            apiToken: undefined,
            oauth: undefined,
          })
        : Effect.fail(new Error("Unauthenticated"));
    },
    listApiTokens: () => Effect.succeed({ tokens: [] }),
    createApiToken: () => Effect.die("not used"),
    revokeApiToken: () => Effect.succeed({ status: "ok" }),
    requestEmailChange: () => Effect.succeed({ status: "ok" }),
    requireStepUp: () => Effect.void,
    verifyEmailChange: () => Effect.succeed({ status: "ok" }),
  };

  const service = createEnterpriseService(
    makeTestEnterpriseConfig({
      db,
      schema,
      origin,
      r2: makeTestR2(),
      // SAFETY: the fake only implements the auth methods these tests exercise.
      auth: auth as any,
      authSecret,
      apns,
    }),
  );

  return { db, service, pushes };
};

const makeTenant = async (context: Context) =>
  runEffect(context.service.createTenant(request(headers), { name: "Acme", slug: "acme" }));

const seedCertificate = async (context: Context, tenantId: string) => {
  const keys = await generateCaKeyPair();
  const jwk = await exportPrivateKeyJwk(keys.privateKey);
  const encrypted = await sealSecret(authSecret, JSON.stringify(jwk));

  context.db.store.apple_push_certificate.push({
    organizationId: tenantId,
    email: "admin@example.com",
    topic: "com.apple.mgmt.External.acme",
    certPem: "-----BEGIN CERTIFICATE-----\nMIIB\n-----END CERTIFICATE-----",
    encryptedKey: encrypted,
    updatedAt: new Date(),
  });
};

const seedDevice = (
  context: Context,
  tenantId: string,
  id: string,
  proto: "apple" | "android" = "apple",
) => {
  const now = new Date();
  context.db.store.device.push({
    id,
    organizationId: tenantId,
    proto,
    status: "enrolled",
    name: id,
    dmIdentifier: `dm-${id}`,
    enrolledAt: now,
    lastSeenAt: now,
  });

  if (proto === "apple")
    context.db.store.device_apple.push({
      deviceId: id,
      token: `${id}-token`,
      pushMagic: `${id}-magic`,
      topic: "com.apple.mgmt.External.acme",
    });
};

const createApplication = (context: Context, tenantId: string) =>
  runEffect(
    context.service.createApplication(request(headers), tenantId, {
      name: "Pages",
      installers: [
        {
          platform: "apple",
          source: "store",
          bundleId: "com.apple.Pages",
          storeId: "361309726",
          version: "14.0",
        },
      ],
    }),
  );

const failure = async <A, E>(effect: Effect.Effect<A, E, any>) =>
  runEffect(effect.pipe(Effect.catch((error) => Effect.succeed(error))));

const earlier = (iso: string) => new Date(Date.parse(iso) - 1).toISOString();

describe("atomic composite saves", () => {
  it("rolls metadata and assignments back when an installer write fails", async () => {
    const context = await makeContext();
    const tenant = await makeTenant(context);
    const created = await createApplication(context, tenant.id);

    const loaded = await runEffect(
      context.service.getApplication(request(headers), tenant.id, created.id),
    );

    context.db.failNextWrite("insert", "application_installer");

    const result = await failure(
      context.service.saveApplication(request(headers), tenant.id, created.id, {
        name: "Renamed",
        expectedUpdatedAt: loaded.updatedAt,
        installers: [
          {
            platform: "apple",
            source: "store",
            bundleId: "com.apple.Numbers",
            storeId: "361304891",
            version: "14.0",
          },
        ],
      }),
    );

    expect(result).not.toMatchObject({ _tag: undefined });

    const saved = await runEffect(
      context.service.getApplication(request(headers), tenant.id, created.id),
    );

    expect(saved.name).toBe("Pages");
    expect(saved.installers.map((installer) => installer.bundleId)).toEqual(["com.apple.Pages"]);
  });

  it("rolls the application back when an assignment write fails", async () => {
    const context = await makeContext();
    const tenant = await makeTenant(context);
    const created = await createApplication(context, tenant.id);
    const group = await runEffect(
      context.service.createGroup(request(headers), tenant.id, { name: "Engineering" }),
    );

    const loaded = await runEffect(
      context.service.getApplication(request(headers), tenant.id, created.id),
    );

    context.db.failNextWrite("insert", "application_group");

    await expect(
      runEffect(
        context.service.saveApplication(request(headers), tenant.id, created.id, {
          name: "Renamed",
          expectedUpdatedAt: loaded.updatedAt,
          assignments: { assign: { groups: [group.id] } },
        }),
      ),
    ).rejects.toBeDefined();

    const saved = await runEffect(
      context.service.getApplication(request(headers), tenant.id, created.id),
    );

    expect(saved.name).toBe("Pages");
    expect(saved.groups).toHaveLength(0);
    expect(context.db.store.application_group).toHaveLength(0);
  });

  it("commits nothing when an installer or assignment target is invalid", async () => {
    const context = await makeContext();
    const tenant = await makeTenant(context);
    const created = await createApplication(context, tenant.id);

    const loaded = await runEffect(
      context.service.getApplication(request(headers), tenant.id, created.id),
    );

    await expect(
      runEffect(
        context.service.saveApplication(request(headers), tenant.id, created.id, {
          name: "Renamed",
          expectedUpdatedAt: loaded.updatedAt,
          installers: [{ platform: "apple", source: "manifest" }],
        }),
      ),
    ).rejects.toBeDefined();

    await expect(
      runEffect(
        context.service.saveApplication(request(headers), tenant.id, created.id, {
          name: "Renamed",
          expectedUpdatedAt: loaded.updatedAt,
          assignments: { assign: { groups: ["group-missing"] } },
        }),
      ),
    ).rejects.toBeDefined();

    const saved = await runEffect(
      context.service.getApplication(request(headers), tenant.id, created.id),
    );

    expect(saved.name).toBe("Pages");
    expect(saved.installers.map((installer) => installer.bundleId)).toEqual(["com.apple.Pages"]);
    expect(saved.groups).toHaveLength(0);
  });

  it("delivers a changed assignment but not a metadata-only save", async () => {
    const context = await makeContext();
    const tenant = await makeTenant(context);
    await seedCertificate(context, tenant.id);
    seedDevice(context, tenant.id, "device-1");
    const group = await runEffect(
      context.service.createGroup(request(headers), tenant.id, {
        name: "Engineering",
        devices: ["device-1"],
      }),
    );
    const created = await createApplication(context, tenant.id);

    const beforeAssignment = context.pushes.length;

    await runEffect(
      context.service.saveApplication(request(headers), tenant.id, created.id, {
        assignments: { assign: { groups: [group.id] } },
      }),
    );

    expect(context.pushes.length).toBeGreaterThan(beforeAssignment);

    const loaded = await runEffect(
      context.service.getApplication(request(headers), tenant.id, created.id),
    );
    const afterAssignment = context.pushes.length;

    await runEffect(
      context.service.saveApplication(request(headers), tenant.id, created.id, {
        name: "Pages (renamed)",
        expectedUpdatedAt: loaded.updatedAt,
      }),
    );

    expect(context.pushes.length).toBe(afterAssignment);

    const renamed = await runEffect(
      context.service.getApplication(request(headers), tenant.id, created.id),
    );

    expect(renamed.name).toBe("Pages (renamed)");
    expect(renamed.groups.map((relation) => relation.id)).toEqual([group.id]);
  });

  it("preserves the stale-write guard across metadata and assignments", async () => {
    const context = await makeContext();
    const tenant = await makeTenant(context);
    const group = await runEffect(
      context.service.createGroup(request(headers), tenant.id, { name: "Engineering" }),
    );
    const created = await createApplication(context, tenant.id);

    const loaded = await runEffect(
      context.service.getApplication(request(headers), tenant.id, created.id),
    );

    await runEffect(
      context.service.saveApplication(request(headers), tenant.id, created.id, {
        name: "Pages 2",
        expectedUpdatedAt: loaded.updatedAt,
      }),
    );

    const stale = await failure(
      context.service.saveApplication(request(headers), tenant.id, created.id, {
        name: "Pages 3",
        expectedUpdatedAt: earlier(loaded.updatedAt),
        assignments: { assign: { groups: [group.id] } },
      }),
    );

    expect(stale).toMatchObject({ _tag: "EnterprisePreconditionFailed" });

    const saved = await runEffect(
      context.service.getApplication(request(headers), tenant.id, created.id),
    );

    expect(saved.name).toBe("Pages 2");
    expect(saved.groups).toHaveLength(0);
  });

  it("saves a group header and membership in one transaction", async () => {
    const context = await makeContext();
    const tenant = await makeTenant(context);
    seedDevice(context, tenant.id, "device-1");
    seedDevice(context, tenant.id, "device-2");
    const group = await runEffect(
      context.service.createGroup(request(headers), tenant.id, {
        name: "Engineering",
        devices: ["device-1"],
      }),
    );

    const loaded = await runEffect(context.service.getGroup(request(headers), tenant.id, group.id));

    context.db.failNextWrite("insert", "group_device");

    await expect(
      runEffect(
        context.service.saveGroup(request(headers), tenant.id, group.id, {
          name: "Platform",
          expectedUpdatedAt: loaded.updatedAt,
          membership: { assign: { devices: ["device-2"] } },
        }),
      ),
    ).rejects.toBeDefined();

    const saved = await runEffect(context.service.getGroup(request(headers), tenant.id, group.id));

    expect(saved.name).toBe("Engineering");
    expect(saved.devices?.map((device) => device.id)).toEqual(["device-1"]);

    const reloaded = await runEffect(
      context.service.getGroup(request(headers), tenant.id, group.id),
    );

    await runEffect(
      context.service.saveGroup(request(headers), tenant.id, group.id, {
        name: "Platform",
        expectedUpdatedAt: reloaded.updatedAt,
        membership: { assign: { devices: ["device-2"] } },
      }),
    );

    const committed = await runEffect(
      context.service.getGroup(request(headers), tenant.id, group.id),
    );

    expect(committed.name).toBe("Platform");
    expect(committed.devices?.map((device) => device.id).sort()).toEqual(["device-1", "device-2"]);
  });

  it("requires the same write permissions for the composite endpoints", () => {
    expect(permissionForMethod("saveApplication")).toBe("applications.write");
    expect(permissionForMethod("saveGroup")).toBe("groups.write");
    for (const removed of [
      "patchApplication",
      "patchApplicationAssignments",
      "patchGroup",
      "patchGroupMembers",
    ])
      expect(permissionForMethod(removed)).toBe("tenant.unmapped");
  });
});
