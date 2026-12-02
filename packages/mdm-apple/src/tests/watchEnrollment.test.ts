import { HttpClientTest } from "./httpClient.js";
import { describe, expect, it } from "vitest";
import { Effect } from "effect";
import { schema } from "@mattrax/enterprise-core";
import { MdmOrigin } from "@mattrax/management-backend";
import { ManagementBackendEnterpriseLive } from "@mattrax/mdm-apple";
import { appleIdentityCertificate, dbRows, makeDb, tableName } from "./fake-db.js";

const origin = "https://enterprise.test";
const authSecret = "watch-enrollment-test-secret";
const mdmOrigin = new MdmOrigin({ url: origin });
const now = new Date("2026-12-01T10:00:00.000Z");

const run = <A, E, R>(effect: Effect.Effect<A, E, R>) =>
  Effect.runPromise(effect.pipe(Effect.provide(HttpClientTest)) as Effect.Effect<A, E, never>);

const setup = (
  overrides: {
    watchEnabled?: boolean;
    abm?: boolean;
    model?: string;
    enrollmentMode?: "device" | "user";
  } = {},
) => {
  const db = makeDb({
    [tableName(schema.organization)]: [
      {
        id: "org-1",
        name: "First",
        slug: "first",
        logo: null,
        metadata: null,
        stripeCustomerId: null,
        appleWatchEnrollmentEnabled: overrides.watchEnabled ?? true,
        createdAt: now,
        updatedAt: now,
      },
    ],
    ...(overrides.abm === false
      ? {}
      : {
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
        }),
    [tableName(schema.scepIssuedCertificate)]: [
      appleIdentityCertificate({ deviceId: "phone-device" }),
    ],
    [tableName(schema.device)]: [
      {
        id: "phone-device",
        organizationId: "org-1",
        proto: "apple",
        status: "enrolled",
        name: "Alice's iPhone",
        serial: "PHONE-SERIAL",
        model: overrides.model ?? "iPhone16,1",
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
        enrollmentMode: overrides.enrollmentMode ?? "device",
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

const scope = {
  _tag: "device" as const,
  udid: "phone-udid",
  identityCertificate: "CN=Device,OU=org-1",
  identityCertificateFingerprintSha256: "fingerprint-phone",
  identityCertificateSerial: "A1:B2:C3",
  mdmOrigin,
};

const watchConfiguration = async (backend: ReturnType<typeof setup>["backend"]) => {
  const items = await run(backend.getAppleDeclarationItems(scope));

  for (const item of items.configurations) {
    const declaration = await run(
      backend.getAppleDeclaration(scope, "configuration", item.identifier),
    );

    if (declaration?.Type === "com.apple.configuration.watch.enrollment")
      return { items, declaration };
  }

  return { items, declaration: null };
};

describe("Apple Watch enrollment configuration", () => {
  it("delivers com.apple.configuration.watch.enrollment for a supervised iPhone", async () => {
    const { db, backend } = setup();
    const { items, declaration } = await watchConfiguration(backend);

    expect(declaration).toMatchObject({
      Type: "com.apple.configuration.watch.enrollment",
      Payload: {
        EnrollmentProfileURL: expect.stringMatching(
          /^https:\/\/enterprise\.test\/api\/v1\/watch\/enrollment-profile\/.+/,
        ),
      },
    });

    const configuration = items.configurations.find(
      (item) => item.identifier === declaration?.Identifier,
    );
    expect(configuration?.serverToken).toBe(declaration?.ServerToken);

    const activation = items.activations.find(
      (item) => item.identifier !== "DAAF574F-36D4-4089-B2E3-D2008B65D5BE",
    );
    expect(
      activation
        ? await run(backend.getAppleDeclaration(scope, "activation", activation.identifier))
        : null,
    ).toMatchObject({
      Type: "com.apple.activation.simple",
      Payload: { StandardConfigurations: [declaration?.Identifier] },
    });

    // A rebuilt device sync produces the same payload, not a random URL.
    const second = await watchConfiguration(setup().backend);
    expect(second.declaration?.Identifier).toBe(declaration?.Identifier);
    expect(dbRows(db, tableName(schema.device))).toHaveLength(1);
  });

  it("stops delivering when the tenant flag is off", async () => {
    const { backend } = setup({ watchEnabled: false });
    const { declaration, items } = await watchConfiguration(backend);

    expect(declaration).toBeNull();
    expect(
      items.configurations.every(
        (item) => item.identifier !== "B7E5C1A9-4D3F-4A2B-8C6E-1F9D0B3A7C52",
      ),
    ).toBe(true);
  });

  it("stops delivering when Apple Business Manager is disconnected", async () => {
    const { backend } = setup({ abm: false });
    const { declaration } = await watchConfiguration(backend);

    expect(declaration).toBeNull();
  });

  it("does not deliver to an iPad or a BYOD iPhone", async () => {
    expect((await watchConfiguration(setup({ model: "iPad14,1" }).backend)).declaration).toBeNull();
    expect(
      (await watchConfiguration(setup({ enrollmentMode: "user" }).backend)).declaration,
    ).toBeNull();
  });
});
