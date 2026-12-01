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

  it("rolls installers back when the assignment step fails", async () => {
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
          assignments: { assign: { groups: [group.id] } },
        }),
      ),
    ).rejects.toBeDefined();

    const saved = await runEffect(
      context.service.getApplication(request(headers), tenant.id, created.id),
    );

    expect(saved.installers.map((installer) => installer.bundleId)).toEqual(["com.apple.Pages"]);
    expect(context.db.store.application_installer).toHaveLength(1);
    expect(context.db.store.application_group).toHaveLength(0);
    expect(context.db.transactionViolations).toHaveLength(0);
  });

  it("rolls the uninstall queue and audits back with the assignment", async () => {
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

    await runEffect(
      context.service.saveApplication(request(headers), tenant.id, created.id, {
        assignments: { assign: { groups: [group.id] } },
      }),
    );
    await runEffect(
      context.service.saveApplication(request(headers), tenant.id, created.id, {
        removeOnUnassign: true,
        expectedUpdatedAt: (
          await runEffect(context.service.getApplication(request(headers), tenant.id, created.id))
        ).updatedAt,
      }),
    );

    context.db.store.application_install.push({
      id: "install-1",
      organizationId: tenant.id,
      deviceId: "device-1",
      applicationId: created.id,
      installerId: null,
      platform: "apple",
      bundleId: "com.apple.Pages",
      createdAt: new Date(),
      updatedAt: new Date(),
    });

    const loaded = await runEffect(
      context.service.getApplication(request(headers), tenant.id, created.id),
    );
    const auditBefore = context.db.store.audit_log.length;

    context.db.failNextWrite("insert", "audit_log");

    await expect(
      runEffect(
        context.service.saveApplication(request(headers), tenant.id, created.id, {
          expectedUpdatedAt: loaded.updatedAt,
          assignments: { unassign: { groups: [group.id] } },
        }),
      ),
    ).rejects.toBeDefined();

    const saved = await runEffect(
      context.service.getApplication(request(headers), tenant.id, created.id),
    );

    expect(saved.groups.map((relation) => relation.id)).toEqual([group.id]);
    expect(context.db.store.application_uninstall).toHaveLength(0);
    expect(context.db.store.device_command).toHaveLength(0);
    expect(context.db.store.audit_log).toHaveLength(auditBefore);
    expect(context.db.transactionViolations).toHaveLength(0);
  });

  it("rolls the header and edge back when inheritance fails", async () => {
    const context = await makeContext();
    const tenant = await makeTenant(context);
    seedDevice(context, tenant.id, "device-1");
    const child = await runEffect(
      context.service.createGroup(request(headers), tenant.id, {
        name: "Child",
        devices: ["device-1"],
      }),
    );
    const parent = await runEffect(
      context.service.createGroup(request(headers), tenant.id, {
        name: "Parent",
        childGroups: [child.id],
      }),
    );

    const loaded = await runEffect(
      context.service.getGroup(request(headers), tenant.id, parent.id),
    );

    // The explicit child edge is removed first; the inheritance refresh then
    // deletes the inherited device row. Fail that delete so both writes must
    // roll back together.
    context.db.failNextWrite("delete", "group_device");

    await expect(
      runEffect(
        context.service.saveGroup(request(headers), tenant.id, parent.id, {
          name: "Parent renamed",
          expectedUpdatedAt: loaded.updatedAt,
          membership: { unassign: { childGroups: [child.id] } },
        }),
      ),
    ).rejects.toBeDefined();

    const saved = await runEffect(context.service.getGroup(request(headers), tenant.id, parent.id));

    expect(saved.name).toBe("Parent");
    expect(saved.childGroups?.map((relation) => relation.id)).toEqual([child.id]);
    expect(saved.devices?.map((device) => device.id)).toEqual(["device-1"]);
    expect(context.db.transactionViolations).toHaveLength(0);
  });

  it("keeps a concurrent kind change when a membership-only save races it", async () => {
    const context = await makeContext();
    const tenant = await makeTenant(context);
    const policy = await runEffect(
      context.service.createPolicy(request(headers), tenant.id, { name: "Baseline" }),
    );
    const group = await runEffect(
      context.service.createGroup(request(headers), tenant.id, { name: "Engineering" }),
    );

    // Another administrator commits a mode change after this request's early
    // reads but before it takes the row lock.
    const transaction = context.db.transaction;
    let raced = false;
    context.db.transaction = (work: any) => {
      if (!raced) {
        raced = true;
        const row = context.db.store.enterprise_group.find((item) => item.id === group.id);
        row.kind = "dynamic";
        row.rules = {
          version: 1,
          all: [{ field: "platform", op: "eq", value: "apple" }],
        };
      }

      return transaction(work);
    };

    await runEffect(
      context.service.saveGroup(request(headers), tenant.id, group.id, {
        membership: { assign: { policies: [policy.id] } },
      }),
    );

    const saved = await runEffect(context.service.getGroup(request(headers), tenant.id, group.id));

    expect(saved.kind).toBe("dynamic");
    expect(saved.rules).toEqual({
      version: 1,
      all: [{ field: "platform", op: "eq", value: "apple" }],
    });
    expect(saved.policies?.map((assignment) => assignment.id)).toEqual([policy.id]);
    expect(context.db.transactionViolations).toHaveLength(0);
  });

  it("wakes only the named device for a device-only membership change", async () => {
    const context = await makeContext();
    const tenant = await makeTenant(context);
    await seedCertificate(context, tenant.id);
    seedDevice(context, tenant.id, "device-1");
    seedDevice(context, tenant.id, "device-2");
    seedDevice(context, tenant.id, "device-3");
    const group = await runEffect(
      context.service.createGroup(request(headers), tenant.id, {
        name: "Engineering",
        devices: ["device-1", "device-2"],
      }),
    );

    const before = context.pushes.length;

    await runEffect(
      context.service.saveGroup(request(headers), tenant.id, group.id, {
        membership: { assign: { devices: ["device-3"] } },
      }),
    );

    expect(context.pushes.slice(before).map((push) => push.pushToken)).toEqual(["device-3-token"]);
    expect(context.db.transactionViolations).toHaveLength(0);
  });

  it("does not bump updatedAt on membership or assignment-only saves", async () => {
    const context = await makeContext();
    const tenant = await makeTenant(context);
    const group = await runEffect(
      context.service.createGroup(request(headers), tenant.id, { name: "Engineering" }),
    );
    const policy = await runEffect(
      context.service.createPolicy(request(headers), tenant.id, { name: "Baseline" }),
    );
    const created = await createApplication(context, tenant.id);

    const loadedGroup = await runEffect(
      context.service.getGroup(request(headers), tenant.id, group.id),
    );

    await runEffect(
      context.service.saveGroup(request(headers), tenant.id, group.id, {
        membership: { assign: { policies: [policy.id] } },
      }),
    );

    const groupAfter = await runEffect(
      context.service.getGroup(request(headers), tenant.id, group.id),
    );

    expect(groupAfter.updatedAt).toBe(loadedGroup.updatedAt);
    expect(groupAfter.policies?.map((assignment) => assignment.id)).toEqual([policy.id]);

    const loadedApplication = await runEffect(
      context.service.getApplication(request(headers), tenant.id, created.id),
    );

    await runEffect(
      context.service.saveApplication(request(headers), tenant.id, created.id, {
        assignments: { assign: { groups: [group.id] } },
      }),
    );

    const applicationAfter = await runEffect(
      context.service.getApplication(request(headers), tenant.id, created.id),
    );

    expect(applicationAfter.updatedAt).toBe(loadedApplication.updatedAt);
    expect(applicationAfter.groups.map((relation) => relation.id)).toEqual([group.id]);
    expect(context.db.transactionViolations).toHaveLength(0);
  });

  it("reports a missing group for an otherwise empty save", async () => {
    const context = await makeContext();
    const tenant = await makeTenant(context);

    const rejected = await failure(
      context.service.saveGroup(request(headers), tenant.id, "group-missing", {}),
    );

    expect(rejected).toMatchObject({ _tag: "EnterpriseNotFound" });
  });

  it("keeps membership edits working when stale dynamic rules reference a deleted group", async () => {
    const context = await makeContext();
    const tenant = await makeTenant(context);
    const policy = await runEffect(
      context.service.createPolicy(request(headers), tenant.id, { name: "Baseline" }),
    );

    // Seed a group whose rules name a group that no longer exists, the kind of
    // legacy row patchGroupMembers used to leave editable.
    const now = new Date();
    context.db.store.enterprise_group.push({
      id: "group-stale",
      organizationId: tenant.id,
      name: "Legacy dynamic",
      notes: null,
      kind: "dynamic",
      rules: {
        version: 1,
        all: [{ field: "group", op: "in", value: ["group-deleted"] }],
      },
      directoryGroupId: null,
      lastEvaluatedAt: null,
      createdAt: now,
      updatedAt: now,
    });

    await runEffect(
      context.service.saveGroup(request(headers), tenant.id, "group-stale", {
        membership: { assign: { policies: [policy.id] } },
      }),
    );

    const saved = await runEffect(
      context.service.getGroup(request(headers), tenant.id, "group-stale"),
    );

    expect(saved.policies?.map((assignment) => assignment.id)).toEqual([policy.id]);
    expect(saved.kind).toBe("dynamic");
    expect(context.db.transactionViolations).toHaveLength(0);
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
