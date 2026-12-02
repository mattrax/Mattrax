import { HttpClientTest } from "./httpClient.js";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { Effect } from "effect";
import { schema } from "@mattrax/enterprise-core";
import { AppleDeviceEvent, MdmOrigin } from "@mattrax/management-backend";
import {
  ManagementBackendEnterpriseLive,
  buildSharedDeviceConfigurationSettings,
  buildSharedIpadRestrictionsProfile,
  sharedDeviceConfigurationFromSettingsPayload,
  sharedIpadRestrictionsProfileIdentifier,
  SHARED_IPAD_ICLOUD_RESTRICTION_KEYS,
} from "@mattrax/mdm-apple";
import { isAppleSharedIpadSettingsDevice } from "@mattrax/enterprise-domain";
import { appleIdentityCertificate, dbRows, makeDb, tableName } from "./fake-db.js";
import type { Row } from "./fake-db.js";

const origin = "https://shared-ipad.test";
const authSecret = "shared-ipad-secret";
const mdmOrigin = new MdmOrigin({ url: origin });
const now = new Date("2026-12-02T10:00:00.000Z");

beforeEach(() => vi.setSystemTime(now));
afterEach(() => vi.useRealTimers());

const run = <A, E, R>(effect: Effect.Effect<A, E, R>) =>
  Effect.runPromise(effect.pipe(Effect.provide(HttpClientTest)) as Effect.Effect<A, E, never>);

const AuthenticateEvent = AppleDeviceEvent.members[0];
const TokenUpdateEvent = AppleDeviceEvent.members[2];

const setup = () => {
  const db = makeDb({
    [tableName(schema.organization)]: [
      {
        id: "org-1",
        name: "First",
        slug: "first",
        logo: null,
        metadata: null,
        stripeCustomerId: null,
        createdAt: now,
        updatedAt: now,
      },
    ],
    [tableName(schema.scepIssuedCertificate)]: [appleIdentityCertificate({ deviceId: null })],
  });

  const backend = ManagementBackendEnterpriseLive.make({ db: db as any, origin, authSecret });

  return { db, backend };
};

const scope = {
  _tag: "device" as const,
  udid: "udid-ipad-1",
  identityCertificate: "CN=Device,OU=org-1",
  identityCertificateFingerprintSha256: "fingerprint-ipad-1",
  identityCertificateSerial: "A1:B2:C3",
  mdmOrigin,
};

const enroll = async (backend: ReturnType<typeof setup>["backend"]) => {
  await run(
    backend.appleDeviceEvent(
      scope,
      AuthenticateEvent.make({
        serialNumber: "DMPSHARED01",
        model: "iPad13,4",
        enrollmentMode: "device",
      }),
    ),
  );
  await run(
    backend.appleDeviceEvent(
      scope,
      TokenUpdateEvent.make({
        pushToken: "feedface",
        pushMagic: "push-magic",
        topic: "com.apple.mgmt.External.test",
        channel: "device",
        awaitingConfiguration: false,
      }),
    ),
  );
  vi.setSystemTime(new Date(now.getTime() + 60_000));
};

const commands = (db: ReturnType<typeof setup>["db"]) => dbRows(db, tableName(schema.deviceCommand));

const profileText = (command: Row): string => {
  const payload = command.payload as { Payload?: string };
  const encoded = payload.Payload ?? "";

  return new TextDecoder().decode(
    Uint8Array.from(atob(encoded), (character) => character.charCodeAt(0)),
  );
};

const deviceId = (db: ReturnType<typeof setup>["db"]) =>
  String(dbRows(db, tableName(schema.device))[0]!.id);

const configure = (
  db: ReturnType<typeof setup>["db"],
  values: Partial<{ osEdition: string; osVersion: string; model: string }> = {},
) => {
  Object.assign(db.store[tableName(schema.device)]![0]!, {
    osEdition: "iPadOS",
    osVersion: "18.1",
    model: "iPad (10th generation)",
    ...values,
  });
};

const seedEducation = (
  db: ReturnType<typeof setup>["db"],
  settings: {
    maximumUsers: number | null;
    temporarySessionOnly: boolean;
    temporarySessionTimeoutSeconds: number | null;
    guestSessionAllowed: boolean;
    allowIcloud: boolean;
  } | null,
  educationEnabled = true,
) => {
  db.store[tableName(schema.appleSchoolManager)] = [
    {
      __table: tableName(schema.appleSchoolManager),
      organizationId: "org-1",
      educationEnabled,
      sharedIpadSettings: settings,
      status: "active",
      rosterStatus: "unconfigured",
      createdAt: now,
      updatedAt: now,
    },
  ];
};

const checkin = (backend: ReturnType<typeof setup>["backend"]) =>
  run(backend.appleManagementCheckin(scope));

const sharedSettingsCommands = (db: ReturnType<typeof setup>["db"]) =>
  commands(db).filter(
    (row) =>
      row.requestType === "Settings" &&
      sharedDeviceConfigurationFromSettingsPayload(row.payload as any) !== undefined,
  );

const sharedProfileCommands = (db: ReturnType<typeof setup>["db"], id: string) =>
  commands(db).filter((row) => {
    if (row.requestType !== "InstallProfile" && row.requestType !== "RemoveProfile") return false;

    const payload = row.payload as { Identifier?: string; Payload?: string };

    return (
      payload.Identifier === id ||
      (payload.Payload ? profileText(row).includes(id) : false)
    );
  });

describe("Shared iPad settings compiler", () => {
  it("emits Apple's SharedDeviceConfiguration item and omits unset numerics", () => {
    expect(
      buildSharedDeviceConfigurationSettings({
        maximumUsers: 20,
        temporarySessionOnly: true,
        temporarySessionTimeoutSeconds: 3600,
        guestSessionAllowed: false,
        allowIcloud: false,
      }),
    ).toEqual({
      Settings: [
        {
          Item: "SharedDeviceConfiguration",
          ResidentUsers: 20,
          TemporarySessionOnly: true,
          TemporarySessionTimeout: 3600,
        },
      ],
    });

    expect(
      buildSharedDeviceConfigurationSettings({
        maximumUsers: null,
        temporarySessionOnly: false,
        temporarySessionTimeoutSeconds: null,
        guestSessionAllowed: true,
        allowIcloud: true,
      }),
    ).toEqual({
      Settings: [{ Item: "SharedDeviceConfiguration", TemporarySessionOnly: false }],
    });
  });

  it("compiles guest and iCloud access into Apple's restrictions payload", async () => {
    const profile = await buildSharedIpadRestrictionsProfile({
      deviceId: "device-1",
      settings: {
        maximumUsers: 20,
        temporarySessionOnly: true,
        temporarySessionTimeoutSeconds: 3600,
        guestSessionAllowed: false,
        allowIcloud: false,
      },
    });
    const text = new TextDecoder().decode(profile.content);

    expect(profile.identifier).toBe(sharedIpadRestrictionsProfileIdentifier("device-1"));
    expect(text).toContain("com.apple.applicationaccess");
    expect(text).toContain("allowSharedDeviceTemporarySession");
    for (const key of SHARED_IPAD_ICLOUD_RESTRICTION_KEYS) expect(text).toContain(key);
    expect(text).toContain("<false/>");
  });

  it("is scoped to iPads in a device enrollment", () => {
    expect(
      isAppleSharedIpadSettingsDevice({
        proto: "apple",
        enrollmentMode: "device",
        osEdition: "iPadOS 18.1",
        model: "iPad13,4",
      }),
    ).toBe(true);
    expect(
      isAppleSharedIpadSettingsDevice({
        proto: "apple",
        enrollmentMode: "user",
        osEdition: "iPadOS 18.1",
        model: "iPad13,4",
      }),
    ).toBe(false);
    expect(
      isAppleSharedIpadSettingsDevice({
        proto: "apple",
        enrollmentMode: "device",
        osEdition: "iOS 18.1",
        model: "iPhone16,1",
      }),
    ).toBe(false);
    expect(
      isAppleSharedIpadSettingsDevice({
        proto: "apple",
        enrollmentMode: "device",
        osEdition: "macOS 15.1",
        model: "Mac16,1",
      }),
    ).toBe(false);
  });
});

describe("Shared iPad settings check-in delivery", () => {
  it("delivers once, re-delivers on change, and removes on disable", async () => {
    const { db, backend } = setup();

    await enroll(backend);
    configure(db);
    seedEducation(db, {
      maximumUsers: 20,
      temporarySessionOnly: true,
      temporarySessionTimeoutSeconds: 3600,
      guestSessionAllowed: false,
      allowIcloud: false,
    });

    await checkin(backend);

    const id = deviceId(db);
    const first = sharedSettingsCommands(db);
    expect(first).toHaveLength(1);
    expect(sharedDeviceConfigurationFromSettingsPayload(first[0]!.payload as any)).toEqual({
      Item: "SharedDeviceConfiguration",
      ResidentUsers: 20,
      TemporarySessionOnly: true,
      TemporarySessionTimeout: 3600,
    });

    const installed = sharedProfileCommands(db, sharedIpadRestrictionsProfileIdentifier(id));
    expect(installed).toHaveLength(1);
    expect(installed[0]!.requestType).toBe("InstallProfile");
    expect(profileText(installed[0]!)).toContain("allowSharedDeviceTemporarySession");

    // An unchanged check-in is a no-op.
    await checkin(backend);
    expect(sharedSettingsCommands(db)).toHaveLength(1);
    expect(sharedProfileCommands(db, sharedIpadRestrictionsProfileIdentifier(id))).toHaveLength(1);

    // A changed value is delivered again on the next check-in. The restrictions
    // profile is unchanged, so it is not re-installed.
    seedEducation(db, {
      maximumUsers: 30,
      temporarySessionOnly: true,
      temporarySessionTimeoutSeconds: 3600,
      guestSessionAllowed: false,
      allowIcloud: false,
    });
    await checkin(backend);

    const changed = sharedSettingsCommands(db);
    expect(changed).toHaveLength(2);
    expect(
      changed.map((row) => sharedDeviceConfigurationFromSettingsPayload(row.payload as any)),
    ).toContainEqual(expect.objectContaining({ ResidentUsers: 30 }));
    expect(sharedProfileCommands(db, sharedIpadRestrictionsProfileIdentifier(id))).toHaveLength(1);

    // Disabling education removes the restrictions profile and sends no new
    // settings values. Acknowledge the installed profile first, as a device
    // would, so the removal is not waiting behind an in-flight install.
    for (const row of db.store[tableName(schema.deviceCommand)] ?? [])
      if (row.requestType === "InstallProfile") row.status = "succeeded";

    seedEducation(
      db,
      {
        maximumUsers: 30,
        temporarySessionOnly: true,
        temporarySessionTimeoutSeconds: 3600,
        guestSessionAllowed: false,
        allowIcloud: false,
      },
      false,
    );
    await checkin(backend);

    const removals = commands(db).filter(
      (row) =>
        row.requestType === "RemoveProfile" &&
        JSON.stringify(row.payload).includes(sharedIpadRestrictionsProfileIdentifier(id)),
    );
    expect(removals).toHaveLength(1);
    expect(sharedSettingsCommands(db)).toHaveLength(2);
  });

  it("sends nothing to an iPhone or a user-enrolled iPad", async () => {
    const phone = setup();

    await enroll(phone.backend);
    configure(phone.db, { osEdition: "iOS", model: "iPhone16,1" });
    seedEducation(phone.db, {
      maximumUsers: 20,
      temporarySessionOnly: true,
      temporarySessionTimeoutSeconds: 3600,
      guestSessionAllowed: false,
      allowIcloud: false,
    });
    await checkin(phone.backend);

    expect(sharedSettingsCommands(phone.db)).toHaveLength(0);
    expect(
      sharedProfileCommands(phone.db, sharedIpadRestrictionsProfileIdentifier(deviceId(phone.db))),
    ).toHaveLength(0);

    const byod = setup();

    await enroll(byod.backend);
    configure(byod.db);
    Object.assign(byod.db.store[tableName(schema.deviceApple)]![0]!, { enrollmentMode: "user" });
    seedEducation(byod.db, {
      maximumUsers: 20,
      temporarySessionOnly: true,
      temporarySessionTimeoutSeconds: 3600,
      guestSessionAllowed: false,
      allowIcloud: false,
    });
    await checkin(byod.backend);

    expect(sharedSettingsCommands(byod.db)).toHaveLength(0);
  });
});
