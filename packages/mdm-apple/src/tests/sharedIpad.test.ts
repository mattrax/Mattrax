import { HttpClientTest } from "./httpClient.js";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { Effect, Schema } from "effect";
import { readFileSync } from "node:fs";
import { parse as parseYaml } from "yaml";
import { parsePlist, PlistValue, serializePlistTrusted } from "@mattrax/plist";
import { schema } from "@mattrax/enterprise-core";
import { AppleDeviceEvent, MdmOrigin } from "@mattrax/management-backend";
import {
  ManagementBackendEnterpriseLive,
  buildSharedDeviceConfigurationSettings,
  buildSharedIpadRestrictionsProfile,
  sharedDeviceConfigurationFromSettingsPayload,
  sharedIpadRestrictionsProfileIdentifier,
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

const commandRows = (db: ReturnType<typeof setup>["db"]) =>
  db.store[tableName(schema.deviceCommand)] ?? [];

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

type TestSettings = {
  maximumUsers: number | null;
  temporarySessionOnly: boolean;
  temporarySessionTimeoutSeconds: number | null;
  guestSessionAllowed: boolean;
  allowIcloud: boolean;
};

const settings = (overrides: Partial<TestSettings> = {}): TestSettings => ({
  maximumUsers: 20,
  temporarySessionOnly: false,
  temporarySessionTimeoutSeconds: 3600,
  guestSessionAllowed: false,
  allowIcloud: false,
  ...overrides,
});

const seedEducation = (
  db: ReturnType<typeof setup>["db"],
  value: TestSettings | null,
  educationEnabled = true,
) => {
  db.store[tableName(schema.appleSchoolManager)] = [
    {
      __table: tableName(schema.appleSchoolManager),
      organizationId: "org-1",
      educationEnabled,
      sharedIpadSettings: value,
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

    return payload.Identifier === id || (payload.Payload ? profileText(row).includes(id) : false);
  });

const acknowledgeProfileCommands = (db: ReturnType<typeof setup>["db"]) => {
  for (const row of commandRows(db)) if (row.requestType === "InstallProfile") row.status = "succeeded";
};

const fixture = parseYaml(
  readFileSync(new URL("./fixtures/apple-shared-ipad.yaml", import.meta.url), "utf8"),
) as {
  settings: { SharedDeviceConfiguration: { keys: Record<string, { sharedipad: string }> } };
  applicationaccess: Record<string, { sharedipad: string }>;
};

describe("Shared iPad settings compiler", () => {
  it("emits exactly the SharedDeviceConfiguration keys present in Apple's schema", () => {
    const built = buildSharedDeviceConfigurationSettings({
      maximumUsers: 20,
      temporarySessionOnly: true,
      temporarySessionTimeoutSeconds: 3600,
      guestSessionAllowed: false,
      allowIcloud: false,
    });

    expect(built).toEqual({
      Settings: [
        {
          Item: "SharedDeviceConfiguration",
          TemporarySessionOnly: true,
          TemporarySessionTimeout: 3600,
        },
      ],
    });

    const emitted = Object.keys(built.Settings[0]!).filter((key) => key !== "Item");
    const allowed = fixture.settings.SharedDeviceConfiguration.keys;
    for (const key of emitted) expect(allowed[key]?.sharedipad).toBe("required");

    expect(
      buildSharedDeviceConfigurationSettings({
        maximumUsers: null,
        temporarySessionOnly: false,
        temporarySessionTimeoutSeconds: null,
        guestSessionAllowed: true,
        allowIcloud: true,
      }),
    ).toEqual({
      Settings: [
        {
          Item: "SharedDeviceConfiguration",
          TemporarySessionOnly: false,
          TemporarySessionTimeout: 0,
        },
      ],
    });

    // Temporary-only stores the resident-user value but omits it from the
    // command; turning the mode off restores it.
    expect(
      buildSharedDeviceConfigurationSettings({
        maximumUsers: 20,
        temporarySessionOnly: true,
        temporarySessionTimeoutSeconds: 3600,
        guestSessionAllowed: true,
        allowIcloud: false,
      }),
    ).toEqual({
      Settings: [
        {
          Item: "SharedDeviceConfiguration",
          TemporarySessionOnly: true,
          TemporarySessionTimeout: 3600,
        },
      ],
    });
  });

  it("survives the DM plist boundary with a Settings array and integer values", async () => {
    const payloads = [
      buildSharedDeviceConfigurationSettings({
        maximumUsers: null,
        temporarySessionOnly: false,
        temporarySessionTimeoutSeconds: null,
        guestSessionAllowed: true,
        allowIcloud: true,
      }),
      buildSharedDeviceConfigurationSettings({
        maximumUsers: 20,
        temporarySessionOnly: false,
        temporarySessionTimeoutSeconds: 3600,
        guestSessionAllowed: false,
        allowIcloud: false,
      }),
      buildSharedDeviceConfigurationSettings({
        maximumUsers: 20,
        temporarySessionOnly: true,
        temporarySessionTimeoutSeconds: null,
        guestSessionAllowed: true,
        allowIcloud: false,
      }),
    ];

    for (const payload of payloads) {
      // This is the exact guard dm-apple's check-in uses before it hands the
      // command to the plist serializer. A null in the item fails it and
      // produces a Settings command with no Settings array.
      expect(Schema.is(PlistValue)(payload)).toBe(true);

      const plist = await Effect.runPromise(
        serializePlistTrusted(Schema.decodeUnknownSync(PlistValue)(payload)),
      );

      expect(plist).toContain("<key>Settings</key>");
      expect(plist).toContain("<array>");
      expect(plist).toContain("<string>SharedDeviceConfiguration</string>");
      expect(plist).not.toContain("<null/>");
    }

    const [emptyTimeout, numbers, temporaryOnly] = payloads;
    expect(emptyTimeout!.Settings[0]?.TemporarySessionTimeout).toBe(0);
    expect(numbers!.Settings[0]).toMatchObject({
      ResidentUsers: 20,
      TemporarySessionTimeout: 3600,
    });
    expect(temporaryOnly!.Settings[0]).not.toHaveProperty("ResidentUsers");
  });

  it("compiles only the sharedipad-required guest restriction", async () => {
    const profile = await buildSharedIpadRestrictionsProfile({
      deviceId: "device-1",
      settings: settings({ guestSessionAllowed: false }),
    });
    const plist = await Effect.runPromise(parsePlist(new TextDecoder().decode(profile.content)));
    const payloads = Schema.decodeUnknownSync(
      Schema.Struct({
        PayloadContent: Schema.Array(Schema.Record(Schema.String, Schema.Unknown)),
      }),
    )(plist).PayloadContent;

    expect(profile.identifier).toBe(sharedIpadRestrictionsProfileIdentifier("device-1"));
    expect(payloads).toHaveLength(1);
    expect(payloads[0]).toMatchObject({
      PayloadType: "com.apple.applicationaccess",
      allowSharedDeviceTemporarySession: false,
    });

    const keys = Object.keys(payloads[0]!).filter(
      (key) =>
        !["PayloadType", "PayloadIdentifier", "PayloadUUID", "PayloadVersion", "PayloadDisplayName"].includes(
          key,
        ),
    );
    expect(keys).toEqual(["allowSharedDeviceTemporarySession"]);
    expect(fixture.applicationaccess.allowSharedDeviceTemporarySession?.sharedipad).toBe(
      "required",
    );

    for (const key of keys) {
      const mode = fixture.applicationaccess[key]?.sharedipad;
      expect(mode).not.toBe("forbidden");
      expect(mode).not.toBe("not-applicable");
    }

    expect(keys.some((key) => key.startsWith("allowCloud"))).toBe(false);
    expect(keys).not.toContain("allowCloudDocumentSync");
    expect(keys).not.toContain("allowCloudBackup");
    expect(keys).not.toContain("allowCloudKeychainSync");
    expect(keys).not.toContain("allowCloudPhotoLibrary");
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
    expect(
      isAppleSharedIpadSettingsDevice({
        proto: "apple",
        enrollmentMode: "device",
        osEdition: "iPadOS",
        osVersion: "12.0",
        model: "iPad13,4",
      }),
    ).toBe(false);
    expect(
      isAppleSharedIpadSettingsDevice({
        proto: "apple",
        enrollmentMode: "device",
        osEdition: "iPadOS",
        osVersion: "13.4",
        model: "iPad13,4",
      }),
    ).toBe(true);
  });
});

describe("Shared iPad settings check-in delivery", () => {
  it("delivers once, re-delivers on change, and removes on disable", async () => {
    const { db, backend } = setup();

    await enroll(backend);
    configure(db);
    seedEducation(db, settings());

    await checkin(backend);

    const id = deviceId(db);
    const first = sharedSettingsCommands(db);
    expect(first).toHaveLength(1);
    expect(sharedDeviceConfigurationFromSettingsPayload(first[0]!.payload as any)).toEqual({
      Item: "SharedDeviceConfiguration",
      ResidentUsers: 20,
      TemporarySessionOnly: false,
      TemporarySessionTimeout: 3600,
    });

    const installed = sharedProfileCommands(db, sharedIpadRestrictionsProfileIdentifier(id));
    expect(installed).toHaveLength(1);
    expect(installed[0]!.requestType).toBe("InstallProfile");
    expect(profileText(installed[0]!)).toContain("allowSharedDeviceTemporarySession");

    await checkin(backend);
    expect(sharedSettingsCommands(db)).toHaveLength(1);
    expect(sharedProfileCommands(db, sharedIpadRestrictionsProfileIdentifier(id))).toHaveLength(1);

    seedEducation(db, settings({ maximumUsers: 30 }));
    await checkin(backend);

    const changed = sharedSettingsCommands(db);
    expect(changed).toHaveLength(2);
    expect(
      changed.map((row) => sharedDeviceConfigurationFromSettingsPayload(row.payload as any)),
    ).toContainEqual(expect.objectContaining({ ResidentUsers: 30 }));
    expect(sharedProfileCommands(db, sharedIpadRestrictionsProfileIdentifier(id))).toHaveLength(1);

    acknowledgeProfileCommands(db);
    seedEducation(db, settings({ maximumUsers: 30 }), false);
    await checkin(backend);

    expect(
      sharedProfileCommands(db, sharedIpadRestrictionsProfileIdentifier(id)).filter(
        (row) => row.requestType === "RemoveProfile",
      ),
    ).toHaveLength(1);
    expect(sharedSettingsCommands(db)).toHaveLength(2);
  });

  it("removes the guest restriction when guest sessions are allowed again", async () => {
    const { db, backend } = setup();

    await enroll(backend);
    configure(db);
    seedEducation(db, settings({ guestSessionAllowed: false }));
    await checkin(backend);

    const id = sharedIpadRestrictionsProfileIdentifier(deviceId(db));
    expect(sharedProfileCommands(db, id)).toHaveLength(1);

    acknowledgeProfileCommands(db);
    seedEducation(db, settings({ guestSessionAllowed: true }));
    await checkin(backend);

    expect(
      sharedProfileCommands(db, id).filter((row) => row.requestType === "RemoveProfile"),
    ).toHaveLength(1);
    expect(
      sharedProfileCommands(db, id).filter((row) => row.requestType === "InstallProfile"),
    ).toHaveLength(1);
  });

  it("does not re-queue when MySQL returns the JSON keys in a different order", async () => {
    const { db, backend } = setup();

    await enroll(backend);
    configure(db);
    seedEducation(db, settings());
    await checkin(backend);

    const row = commandRows(db).find(
      (candidate) =>
        candidate.requestType === "Settings" &&
        sharedDeviceConfigurationFromSettingsPayload(candidate.payload as any) !== undefined,
    );
    expect(row).toBeDefined();

    const item = sharedDeviceConfigurationFromSettingsPayload(row!.payload as any)!;
    row!.payload = {
      Settings: [
        Object.fromEntries(Object.entries(item).reverse()),
      ],
    };
    row!.status = "succeeded";

    await checkin(backend);
    expect(sharedSettingsCommands(db)).toHaveLength(1);
  });

  it("retries a failed or expired attempt only after the retry window", async () => {
    const { db, backend } = setup();

    await enroll(backend);
    configure(db);
    seedEducation(db, settings());
    await checkin(backend);

    const first = commandRows(db).find(
      (candidate) =>
        candidate.requestType === "Settings" &&
        sharedDeviceConfigurationFromSettingsPayload(candidate.payload as any) !== undefined,
    )!;
    first.status = "failed";
    first.updatedAt = now;

    await checkin(backend);
    expect(sharedSettingsCommands(db)).toHaveLength(1);

    vi.setSystemTime(new Date(now.getTime() + 25 * 60 * 60 * 1000));
    await checkin(backend);
    expect(sharedSettingsCommands(db)).toHaveLength(2);

    const second = commandRows(db).filter(
      (candidate) =>
        candidate.requestType === "Settings" &&
        sharedDeviceConfigurationFromSettingsPayload(candidate.payload as any) !== undefined,
    )[1]!;
    second.status = "expired";
    second.updatedAt = new Date(now.getTime() + 25 * 60 * 60 * 1000);

    const before = sharedSettingsCommands(db).length;
    await checkin(backend);
    expect(sharedSettingsCommands(db)).toHaveLength(before);

    vi.setSystemTime(new Date(now.getTime() + 50 * 60 * 60 * 1000));
    await checkin(backend);
    expect(sharedSettingsCommands(db)).toHaveLength(before + 1);
  });

  it("retries cancelled and superseded attempts after the window", async () => {
    const { db, backend } = setup();

    await enroll(backend);
    configure(db);
    seedEducation(db, settings());
    await checkin(backend);

    for (const status of ["cancelled", "superseded"] as const) {
      const rows = commandRows(db).filter(
        (candidate) =>
          candidate.requestType === "Settings" &&
          sharedDeviceConfigurationFromSettingsPayload(candidate.payload as any) !== undefined,
      );
      const latest = rows.at(-1)!;
      latest.status = status;
      latest.updatedAt = new Date(now.getTime() - 25 * 60 * 60 * 1000);

      const before = sharedSettingsCommands(db).length;
      await checkin(backend);
      expect(sharedSettingsCommands(db)).toHaveLength(before + 1);
    }
  });

  it("waits for an in-flight install before queuing removal", async () => {
    const { db, backend } = setup();

    await enroll(backend);
    configure(db);
    seedEducation(db, settings());
    await checkin(backend);

    const id = sharedIpadRestrictionsProfileIdentifier(deviceId(db));
    expect(sharedProfileCommands(db, id)).toHaveLength(1);
    expect(sharedProfileCommands(db, id)[0]!.status).toBe("queued");

    seedEducation(db, settings(), false);
    await checkin(backend);

    expect(
      sharedProfileCommands(db, id).filter((row) => row.requestType === "RemoveProfile"),
    ).toHaveLength(0);

    for (const row of commandRows(db)) if (row.requestType === "InstallProfile") row.status = "succeeded";
    await checkin(backend);

    expect(
      sharedProfileCommands(db, id).filter((row) => row.requestType === "RemoveProfile"),
    ).toHaveLength(1);
  });

  it("removes the guest restriction after the last ASM credential disables education", async () => {
    const { db, backend } = setup();

    await enroll(backend);
    configure(db);
    seedEducation(db, settings());
    await checkin(backend);
    acknowledgeProfileCommands(db);

    // What clearAsmApiCredential/clearAsmRosterCredential persist when the
    // other credential is absent: the row stays, education turns off.
    const row = db.store[tableName(schema.appleSchoolManager)]![0]!;
    row.educationEnabled = false;

    await checkin(backend);

    const id = sharedIpadRestrictionsProfileIdentifier(deviceId(db));
    expect(
      sharedProfileCommands(db, id).filter((candidate) => candidate.requestType === "RemoveProfile"),
    ).toHaveLength(1);
  });

  it("coexists with legacy policy reconciliation across check-ins", async () => {
    const { db, backend } = setup();

    await enroll(backend);
    configure(db, { osVersion: "14.0" });
    seedEducation(db, settings());
    await checkin(backend);

    const id = sharedIpadRestrictionsProfileIdentifier(deviceId(db));
    expect(sharedProfileCommands(db, id)).toHaveLength(1);

    acknowledgeProfileCommands(db);

    for (let run = 0; run < 3; run++) {
      vi.setSystemTime(new Date(now.getTime() + (run + 2) * 60 * 60 * 1000));
      await checkin(backend);
    }

    expect(
      sharedProfileCommands(db, id).filter((row) => row.requestType === "RemoveProfile"),
    ).toHaveLength(0);
    expect(
      sharedProfileCommands(db, id).filter((row) => row.requestType === "InstallProfile"),
    ).toHaveLength(1);
  });

  it("sends nothing to an iPhone or a user-enrolled iPad", async () => {
    const phone = setup();

    await enroll(phone.backend);
    configure(phone.db, { osEdition: "iOS", model: "iPhone16,1" });
    seedEducation(phone.db, settings());
    await checkin(phone.backend);

    expect(sharedSettingsCommands(phone.db)).toHaveLength(0);
    expect(
      sharedProfileCommands(phone.db, sharedIpadRestrictionsProfileIdentifier(deviceId(phone.db))),
    ).toHaveLength(0);

    const byod = setup();

    await enroll(byod.backend);
    configure(byod.db);
    Object.assign(byod.db.store[tableName(schema.deviceApple)]![0]!, { enrollmentMode: "user" });
    seedEducation(byod.db, settings());
    await checkin(byod.backend);

    expect(sharedSettingsCommands(byod.db)).toHaveLength(0);
  });
});
