import { Effect } from "effect";
import { describe, expect, it } from "vitest";
import { GroupId } from "@mattrax/crypto";
import { AndroidManagement } from "@mattrax/dm-android";
import { createEnterpriseService } from "@mattrax/enterprise-api";
import {
  makeDb,
  makeTestEnterpriseConfig,
  makeTestR2,
  request,
  runEffect,
  schema,
} from "./helpers.js";

const organizationId = "org-1";
const now = new Date("2026-11-20T12:00:00.000Z");

const androidConfig = {
  serviceAccount: {
    clientEmail: "android@example.test",
    privateKeyPem: "test-key",
    projectId: "test-project",
  },
};

const installer = (overrides: Record<string, unknown> = {}) => ({
  id: "installer-1",
  organizationId,
  applicationId: "app-android",
  platform: "android",
  source: "store",
  bundleId: "com.example.android",
  version: "1.0",
  manifestUrl: null,
  storeId: "111111",
  minOsVersion: null,
  requiredCapability: null,
  priority: 0,
  provisioningExpiresAt: null,
  createdAt: now,
  updatedAt: now,
  ...overrides,
});

const makeContext = () => {
  const db = makeDb();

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
  db.store.organization.push({
    id: organizationId,
    name: "Acme",
    slug: "acme",
    createdAt: now,
    updatedAt: now,
  });
  db.store.member.push({
    id: "member-1",
    organizationId,
    accountId: user.id,
    role: "owner",
    createdAt: now,
    updatedAt: now,
  });

  for (const id of ["android-1", "android-2"])
    db.store.device.push({
      id,
      organizationId,
      proto: "android",
      status: "enrolled",
      name: id,
      serial: id,
      dmIdentifier: `enterprises/ENT/devices/${id}`,
      osEdition: "Android",
      osVersion: "14",
      enrolledAt: now,
      lastSeenAt: now,
    });

  db.store.application.push({
    id: "app-android",
    organizationId,
    name: "Example",
    platform: "android",
    source: "store",
    bundleId: "com.example.android",
    storeId: "111111",
    version: "1.0",
    notes: null,
    availability: "available",
    createdAt: now,
    updatedAt: now,
  });
  db.store.application_installer.push(installer());
  db.store.application_device.push({ deviceId: "android-1", applicationId: "app-android" });

  db.store.android_enterprise.push({
    organizationId,
    enterpriseName: "enterprises/ENT",
    status: "active",
    createdAt: now,
    updatedAt: now,
  });

  const auth = {
    requireUser: (input: any) => {
      const headers = input instanceof Request ? Object.fromEntries(input.headers) : input.headers;

      return headers.cookie
        ? Effect.succeed({ user, apiToken: undefined })
        : Effect.fail(new Error("unauthenticated"));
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
      origin: "https://enterprise.test",
      r2: makeTestR2(),
      auth: auth as never,
      authSecret: "android-application-patch-secret",
      android: androidConfig,
    }),
  );

  const patched: Array<string> = [];
  const android = AndroidManagement.of({
    patchPolicy: () => Effect.void,
    patchDevice: (input: { deviceName: string }) => {
      patched.push(input.deviceName);

      return Effect.void;
    },
  } as never);

  return {
    db,
    patched,
    android,
    service,
    headers: { cookie: "mattrax_session=test" },
  };
};

describe("Android application patch", () => {
  it("does not recompile policies for a metadata-only save", async () => {
    const { db, patched, android, service, headers } = makeContext();
    const before = db.store.application_installer[0].updatedAt;

    await runEffect(
      service
        .patchApplication(request(headers), organizationId, "app-android", {
          name: "Renamed",
          notes: "Updated notes",
          installers: [
            {
              id: "installer-1",
              platform: "android",
              source: "store",
              bundleId: "com.example.android",
              version: "1.0",
              storeId: "111111",
            },
          ],
        })
        .pipe(Effect.provideService(AndroidManagement, android)),
    );

    expect(db.store.application.find((row) => row.id === "app-android")!.name).toBe("Renamed");
    expect(db.store.application_installer[0].updatedAt).toBe(before);
    expect(patched).toEqual([]);
    expect(db.store.android_device).toEqual([]);
  });

it("validates every assigned group in one query", async () => {
    const { db, android, service, headers } = makeContext();
    const groupIds = ["group-1", "group-2", "group-3"];

    for (const id of groupIds)
      db.store.enterprise_group.push({
        id,
        organizationId,
        name: id,
        kind: "static",
        createdAt: now,
        updatedAt: now,
      });

    let groupSelects = 0;
    const select = db.select.bind(db);

    (db as any).select = (fields: any) => {
      const builder = select(fields);
      const from = builder.from.bind(builder);

      builder.from = (table: any) => {
        if (table === schema.enterpriseGroup) groupSelects++;

        return from(table);
      };

      return builder;
    };

    await runEffect(
      service
        .patchApplicationAssignments(request(headers), organizationId, "app-android", {
          assign: { groups: groupIds.map((id) => GroupId.fromParam(id)) },
        })
        .pipe(Effect.provideService(AndroidManagement, android)),
    );

    expect(groupSelects).toBe(1);
    expect(db.store.application_group.map((row) => row.groupId).sort()).toEqual(groupIds);
  });

  it("resyncs only the assigned Android devices when an installer changes", async () => {
    const { db, patched, android, service, headers } = makeContext();

    await runEffect(
      service
        .patchApplication(request(headers), organizationId, "app-android", {
          name: "Example",
          installers: [
            {
              id: "installer-1",
              platform: "android",
              source: "store",
              bundleId: "com.example.android",
              version: "2.0",
              storeId: "111111",
            },
          ],
        })
        .pipe(Effect.provideService(AndroidManagement, android)),
    );

    expect(db.store.application_installer[0].version).toBe("2.0");
    expect(patched).toEqual(["enterprises/ENT/devices/android-1"]);
    expect(db.store.android_device.map((row) => row.deviceId)).toEqual(["android-1"]);
  });
});
