import { HttpClientTest } from "./httpClient.js";
import { describe, expect, it } from "vitest";
import { Effect } from "effect";
import { schema } from "@mattrax/enterprise-core";
import { AppleDeviceEvent, MdmOrigin } from "@mattrax/management-backend";
import { verifyAppleWatchPairingToken } from "@mattrax/dm-apple";
import { ManagementBackendEnterpriseLive } from "@mattrax/mdm-apple";
import { appleIdentityCertificate, dbRows, makeDb, tableName } from "./fake-db.js";

const origin = "https://enterprise.test";
const authSecret = "watch-pairing-test-secret";
const mdmOrigin = new MdmOrigin({ url: origin });
const now = new Date("2026-12-01T10:00:00.000Z");

const run = <A, E, R>(effect: Effect.Effect<A, E, R>) =>
  Effect.runPromise(effect.pipe(Effect.provide(HttpClientTest)) as Effect.Effect<A, E, never>);

const AuthenticateEvent = AppleDeviceEvent.members[0];
const WatchPairingEvent = AppleDeviceEvent.members[7];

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
        appleWatchEnrollmentEnabled: true,
        createdAt: now,
        updatedAt: now,
      },
    ],
    [tableName(schema.appleBusinessManager)]: [
      {
        organizationId: "org-1",
        credentialType: "abm_api",
        encryptedToken: "sealed",
        status: "active",
        createdAt: now,
        updatedAt: now,
      },
    ],
    [tableName(schema.scepIssuedCertificate)]: [appleIdentityCertificate({ deviceId: null })],
    [tableName(schema.device)]: [
      {
        id: "phone-device",
        organizationId: "org-1",
        proto: "apple",
        status: "enrolled",
        name: "Alice's iPhone",
        serial: "PHONE-SERIAL",
        model: "iPhone16,1",
        osEdition: "iOS",
        osVersion: "18.0",
        dmIdentifier: "phone-udid",
        dmIdentityFingerprint: "fingerprint-phone",
        enrolledAt: now,
        lastSeenAt: now,
        createdAt: now,
        updatedAt: now,
      },
    ],
    [tableName(schema.deviceApple)]: [
      {
        deviceId: "phone-device",
        enrollmentMode: "device",
        enrollmentId: null,
        token: "phone-token",
        pushMagic: "phone-push",
        topic: "com.apple.mgmt.External.test",
      },
    ],
  });

  // SAFETY: the fake store implements only the query chains this test exercises.
  const backend = ManagementBackendEnterpriseLive.make({ db: db as any, origin, authSecret });

  return { db, backend };
};

const phoneScope = {
  _tag: "device" as const,
  udid: "phone-udid",
  identityCertificate: "CN=Device,OU=org-1",
  identityCertificateFingerprintSha256: "fingerprint-phone",
  identityCertificateSerial: "A1:B2:C3",
  mdmOrigin,
};

const watchScope = {
  ...phoneScope,
  udid: "watch-udid",
  identityCertificateFingerprintSha256: "fingerprint-watch",
};

describe("Apple Watch pairing", () => {
  it("issues a signed token only to an enrolled device-channel iPhone", async () => {
    const { backend } = setup();

    const result = await run(
      backend.appleDeviceEvent(
        phoneScope,
        WatchPairingEvent.make({
          phoneUdid: "phone-udid",
          watchUdid: "watch-udid",
          securityToken: "11111111-2222-3333-4444-555555555555",
        }),
      ),
    );

    expect(result).toMatchObject({ pairingToken: expect.any(String) });

    const verified = await verifyAppleWatchPairingToken(
      authSecret,
      (result as { pairingToken: string }).pairingToken,
      { phoneUdid: "phone-udid", watchUdid: "watch-udid" },
    );

    expect(verified).toMatchObject({
      phoneUdid: "phone-udid",
      watchUdid: "watch-udid",
      securityToken: "11111111-2222-3333-4444-555555555555",
    });
  });

  it("rejects a token request carrying a certificate that is not the phone's", async () => {
    const { backend } = setup();

    await expect(
      run(
        backend.appleDeviceEvent(
          { ...phoneScope, identityCertificateFingerprintSha256: "forged-fingerprint" },
          WatchPairingEvent.make({
            phoneUdid: "phone-udid",
            watchUdid: "watch-udid",
            securityToken: "11111111-2222-3333-4444-555555555555",
          }),
        ),
      ),
    ).rejects.toMatchObject({ _tag: "UnknownDevice" });
  });

  it("rejects pairing when the tenant flag is off", async () => {
    const { db, backend } = setup();
    const org = db.store[tableName(schema.organization)].find((row) => row.id === "org-1");
    org!.appleWatchEnrollmentEnabled = false;

    await expect(
      run(
        backend.appleDeviceEvent(
          phoneScope,
          WatchPairingEvent.make({
            phoneUdid: "phone-udid",
            watchUdid: "watch-udid",
            securityToken: "11111111-2222-3333-4444-555555555555",
          }),
        ),
      ),
    ).rejects.toMatchObject({ _tag: "UnknownDevice" });
  });

  it("rejects pairing when ABM is disconnected even if the flag is on", async () => {
    const { db, backend } = setup();
    db.store[tableName(schema.appleBusinessManager)] = [];

    await expect(
      run(
        backend.appleDeviceEvent(
          phoneScope,
          WatchPairingEvent.make({
            phoneUdid: "phone-udid",
            watchUdid: "watch-udid",
            securityToken: "11111111-2222-3333-4444-555555555555",
          }),
        ),
      ),
    ).rejects.toMatchObject({ _tag: "UnknownDevice" });
  });

  it("rejects a token request that names another phone", async () => {
    const { backend } = setup();

    await expect(
      run(
        backend.appleDeviceEvent(
          phoneScope,
          WatchPairingEvent.make({
            phoneUdid: "someone-else",
            watchUdid: "watch-udid",
            securityToken: "11111111-2222-3333-4444-555555555555",
          }),
        ),
      ),
    ).rejects.toMatchObject({ _tag: "UnknownDevice" });
  });

  it("links an enrolling watch to the phone that minted its token", async () => {
    const { db, backend } = setup();

    await run(
      backend.appleDeviceEvent(
        watchScope,
        AuthenticateEvent.make({
          serialNumber: "WATCH-SERIAL",
          model: "Watch6,1",
          osVersion: "10.0",
          enrollmentMode: "device",
          watchPairing: { phoneUdid: "phone-udid", watchUdid: "watch-udid" },
        }),
      ),
    );

    const watch = dbRows(db, tableName(schema.device)).find(
      (device) => device.dmIdentifier === "watch-udid",
    );
    expect(watch).toMatchObject({
      proto: "apple",
      model: "Watch6,1",
      osVersion: "10.0",
    });

    const watchApple = dbRows(db, tableName(schema.deviceApple)).find(
      (row) => row.deviceId === watch?.id,
    );
    expect(watchApple).toMatchObject({
      pairedPhoneUdid: "phone-udid",
    });
    expect(watchApple?.pairedAt).toBeInstanceOf(Date);
  });
});
