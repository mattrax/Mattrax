import { describe, expect, it } from "vitest";
import { HttpClientTest } from "./httpClient.js";
import { Effect, Schema } from "effect";
import * as asn1js from "asn1js";
import * as pkijs from "pkijs";
import {
  arrayBufferToBase64,
  exportPrivateKeyJwk,
  pemDecode,
  generateCaKeyPair,
  sealSecret,
} from "@mattrax/crypto";
import {
  certificateSerialHex,
  certToPem,
  createCaCertificate,
  describeScepCa,
  pemToCert,
  signScepCsr,
} from "@mattrax/scep";
import { MdmOrigin, UnknownDevice } from "@mattrax/management-backend";
import type { WindowsManagementRequest } from "@mattrax/management-backend";
import {
  createWindowsEnrollmentToken,
  createWindowsTenantToken,
  createWindowsBackend,
  certificateAttribute,
  makeFederatedTokenVerifier,
  verifyWindowsEnrollmentToken,
  verifyWindowsEnrollmentTokenDetailed,
  verifyWindowsTenantToken,
  verifyWindowsTenantTokenDetailed,
  windowsTenantTokenExpiresAt,
} from "@mattrax/mdm-windows";
import { dbRows, makeDb, tableName, dateValue } from "./fake-db.js";
import type { Store } from "./fake-db.js";
import {
  WINDOWS_APPLICATION_INVENTORY_REQUESTS,
  WINDOWS_APPLICATION_INVENTORY_URI,
  WINDOWS_INVENTORY_REQUESTS,
  WINDOWS_INVENTORY_URI,
  WINDOWS_MDM_PROVIDER_ID,
  windowsUnenrollUri,
} from "@mattrax/mdm-windows";
import {
  WINDOWS_POLICY_DELETE_REQUEST_TYPE,
  WINDOWS_POLICY_REPLACE_REQUEST_TYPE,
  WINDOWS_UNENROLL_REQUEST_TYPE,
} from "@mattrax/mdm-windows";
import {
  parsePlanLimits,
  pruneWindowsFailures,
  recordWindowsFailure,
  schema,
} from "@mattrax/enterprise-core";
import type { Row } from "./fake-db.js";

if (typeof crypto !== "undefined" && crypto.subtle !== undefined) {
  try {
    pkijs.getEngine();
  } catch {
    pkijs.setEngine("WebCrypto", crypto, crypto.subtle);
  }
}

const origin = "https://windows.test";

const NOW = Date.parse("2026-11-01T00:00:00Z");

/** Validity windows are checked against the real clock, so valid fixtures use a fixed future date. */
const FUTURE = new Date(NOW + 365 * 24 * 60 * 60 * 1000);

const authSecret = "windows-test-secret";

// WSTEP enrollment tokens are "<subject>.<issued-at-seconds>.<base64url HMAC>".
const WINDOWS_AUTH_TOKEN = /^[^.\s]+\.\d{10}\.[A-Za-z0-9_-]{43}$/;

const mdmOrigin = new MdmOrigin({ url: origin });

const run = <A, E, R>(effect: Effect.Effect<A, E, R>) =>
  Effect.runPromise(effect.pipe(Effect.provide(HttpClientTest)) as Effect.Effect<A, E, never>);

const buildCa = async () => {
  const keyPair = await generateCaKeyPair();
  const privateKeyJwk = await exportPrivateKeyJwk(keyPair.privateKey);
  const certificate = await createCaCertificate(keyPair, "Mattrax Windows Test CA");

  return { certPem: certToPem(certificate), privateKeyJwk, certificate };
};

// RSA key generation is by far the most expensive work in this file. CA
// material is read-only: every test still gets its own fake database, and the
// two fixtures rotate so two CA requests inside one test never share a key.
let caFixtures: Array<Awaited<ReturnType<typeof buildCa>>> | undefined;
let caCursor = 0;

const makeCa = async (): Promise<Awaited<ReturnType<typeof buildCa>>> => {
  caFixtures ??= [await buildCa(), await buildCa()];
  const fixture = caFixtures[caCursor % caFixtures.length]!;
  caCursor += 1;

  return fixture;
};

const buildCsr = async (commonName: string) => {
  const keyPair = await generateCaKeyPair();
  const csr = new pkijs.CertificationRequest();
  csr.version = 0;
  csr.subject = new pkijs.RelativeDistinguishedNames({
    typesAndValues: [
      new pkijs.AttributeTypeAndValue({
        type: "2.5.4.3",
        value: new asn1js.Utf8String({ value: commonName }),
      }),
    ],
  });
  await csr.subjectPublicKeyInfo.importKey(keyPair.publicKey);
  await csr.sign(keyPair.privateKey, "SHA-256");

  return arrayBufferToBase64(csr.toSchema().toBER(false));
};

// A CSR is an immutable request; signing still happens per test with that
// test's own CA, so caching the encoded request by subject keeps signatures and
// database state independent.
const csrFixtures = new Map<string, Promise<string>>();

const makeCsr = (commonName = "DESKTOP-TEST"): Promise<string> => {
  let csr = csrFixtures.get(commonName);

  if (!csr) {
    csr = buildCsr(commonName);
    csrFixtures.set(commonName, csr);
  }

  return csr;
};

const organizationRow = (id: string, createdAt: Date) => ({
  id,
  name: id,
  slug: id,
  logo: null,
  metadata: null,
  billingPlan: "free",
  billingStatus: "active",
  createdAt,
  updatedAt: createdAt,
});

const enrollmentRow = (organizationId: string) => ({
  id: `enrollment-${organizationId}`,
  organizationId,
  code: null,
  enabledApple: true,
  enabledWindows: true,
  enabledAndroid: false,
  enabledAssetTag: false,
  maxDevices: 100,
  createdAt: new Date("2024-01-01T00:00:00Z"),
  updatedAt: new Date("2024-01-01T00:00:00Z"),
});

const issuedCertificateRow = (serial: string, deviceId: string, overrides: Row = {}): Row => ({
  __table: tableName(schema.scepIssuedCertificate),
  serial,
  organizationId: "org-early",
  enrollmentId: null,
  deviceId,
  byodEnrollmentId: null,
  caFingerprintSha256: null,
  notAfter: FUTURE,
  revokedAt: null,
  createdAt: new Date("2024-01-01T00:00:00Z"),
  ...overrides,
});

const identityDerBase64 = (certificatePem: string) =>
  arrayBufferToBase64(pemDecode("CERTIFICATE", certificatePem));

type EnrollmentIdentityProof = {
  readonly identityCertificate?: string;
  readonly identityCertificateSerial?: string;
  readonly identityCertificateDerBase64?: string;
};

const setup = async (
  overrides: {
    windowsOrganizationId?: string | null;
    requireDeviceIdentity?: boolean;
    tenantTokenTtlSeconds?: number;
    planLimits?: ReturnType<typeof parsePlanLimits>;
    devices?: Array<Row>;
    certificates?: Array<Row>;
    includeLateCa?: boolean;
    ssoConfig?: Array<Row>;
    federated?: Parameters<typeof createWindowsBackend>[0]["federated"];
  } = {},
) => {
  const ca = await makeCa();
  const lateCa = overrides.includeLateCa ? await makeCa() : null;

  const initial: Store = {
    [tableName(schema.organization)]: [
      organizationRow("org-late", new Date("2024-02-01T00:00:00Z")),
      organizationRow("org-early", new Date("2024-01-01T00:00:00Z")),
    ],
    [tableName(schema.scepCa)]: [
      {
        id: 1,
        organizationId: "org-early",
        certPem: ca.certPem,
        privateKeyJwk: ca.privateKeyJwk,
        source: "generated",
        createdAt: new Date(NOW),
        rotatedAt: null,
      },
      ...(lateCa
        ? [
            {
              id: 2,
              organizationId: "org-late",
              certPem: lateCa.certPem,
              privateKeyJwk: lateCa.privateKeyJwk,
              source: "generated",
              createdAt: new Date(NOW),
              rotatedAt: null,
            },
          ]
        : []),
    ],
    [tableName(schema.enterpriseEnrollment)]: [
      enrollmentRow("org-late"),
      enrollmentRow("org-early"),
    ],
  };

  if (overrides.devices) initial[tableName(schema.device)] = overrides.devices;

  if (overrides.certificates)
    initial[tableName(schema.scepIssuedCertificate)] = overrides.certificates;

  if (overrides.ssoConfig) initial[tableName(schema.ssoConfig)] = overrides.ssoConfig;

  const db = makeDb(initial);

  // SAFETY: The fake store implements only the query chains these tests exercise.
  const backend = createWindowsBackend({
    db: db as any,
    origin,
    authSecret,
    windowsOrganizationId:
      overrides.windowsOrganizationId === null
        ? undefined
        : (overrides.windowsOrganizationId ?? "org-early"),
    requireDeviceIdentity: overrides.requireDeviceIdentity,
    tenantTokenTtlSeconds: overrides.tenantTokenTtlSeconds,
    planLimits: overrides.planLimits,
    federated: overrides.federated,
  });

  return { ca, lateCa, db, backend };
};

const signTestIdentity = async (
  ca: Awaited<ReturnType<typeof makeCa>>,
  commonName: string,
  organizationId = "org-early",
) => {
  const signed = await run(
    signScepCsr({
      csr: await makeCsr(commonName),
      caCertPem: ca.certPem,
      caPrivateKeyJwk: ca.privateKeyJwk,
      notBefore: new Date(NOW - 1_000),
      notAfter: FUTURE,
      deviceId: commonName,
      organizationalUnit: organizationId,
    }),
  );
  const serial = certificateSerialHex(signed.certificate);

  return {
    signed,
    serial,
    proof: {
      identityCertificate: `O=Mattrax, OU=${organizationId}, CN=${commonName}`,
      identityCertificateSerial: serial,
      identityCertificateDerBase64: identityDerBase64(signed.certificatePem),
    } satisfies EnrollmentIdentityProof,
  };
};

const enrollmentRequest = (
  authToken: string,
  csr: string,
  deviceId = "device-1",
  proof?: EnrollmentIdentityProof,
) => ({
  authToken,
  csr,
  deviceId,
  deviceName: "DESKTOP-TEST",
  enrollmentType: "Full",
  context: { DeviceID: deviceId, DeviceName: "DESKTOP-TEST" },
  mdmOrigin,
  ...proof,
});

/**
 * Mark the seeded devices as freshly inventoried so tests that assert on
 * policy/operator commands are not coupled to the inventory `Get` requests that
 * a genuinely new device receives on its first check-in.
 */
const commandPayload = (row: Row): Schema.JsonObject | undefined =>
  Schema.is(Schema.JsonObject)(row.payload) ? row.payload : undefined;

const suppressInventory = (db: ReturnType<typeof makeDb>) => {
  const now = FUTURE;

  for (const row of db.store[tableName(schema.device)] ?? []) {
    row.inventoryRequestedAt = now;
    row.inventoryUpdatedAt = now;
    row.applicationsRequestedAt = now;
    row.applicationsUpdatedAt = now;
  }
};

const federatedTenantId = "11111111-1111-1111-1111-111111111111";

const federatedAudience = "22222222-2222-2222-2222-222222222222";

const base64Url = (value: Uint8Array | string): string => {
  const bytes = Schema.is(Schema.String)(value) ? new TextEncoder().encode(value) : value;
  let binary = "";

  for (const byte of bytes) binary += String.fromCharCode(byte);

  return btoa(binary).replaceAll("+", "-").replaceAll("/", "_").replace(/=+$/, "");
};

const buildFederatedSigner = async () => {
  const pair = await crypto.subtle.generateKey(
    {
      name: "RSASSA-PKCS1-v1_5",
      modulusLength: 2048,
      publicExponent: new Uint8Array([1, 0, 1]),
      hash: "SHA-256",
    },
    true,
    ["sign", "verify"],
  );

  const publicJwk = await crypto.subtle.exportKey("jwk", pair.publicKey);

  return {
    privateKey: pair.privateKey,
    jwks: {
      keys: [
        {
          kty: "RSA",
          kid: "federated-test-key",
          use: "sig",
          alg: "RS256",
          n: publicJwk.n!,
          e: publicJwk.e!,
        },
      ],
    },
  };
};

// Signing keys are read-only and signing happens per test. Two rotating
// fixtures keep consecutive signers distinct (the JWKS-refresh tests rely on
// that) without generating an RSA key in every test.
let federatedSigners: Array<Awaited<ReturnType<typeof buildFederatedSigner>>> | undefined;
let signerCursor = 0;

const makeFederatedSigner = async (): Promise<Awaited<ReturnType<typeof buildFederatedSigner>>> => {
  federatedSigners ??= [await buildFederatedSigner(), await buildFederatedSigner()];
  const signer = federatedSigners[signerCursor % federatedSigners.length]!;
  signerCursor += 1;

  return signer;
};

const makeFederatedToken = async (
  signer: Awaited<ReturnType<typeof makeFederatedSigner>>,
  overrides: Row = {},
  kid = "federated-test-key",
) => {
  const header = base64Url(JSON.stringify({ alg: "RS256", typ: "JWT", kid }));
  const now = Math.floor(NOW / 1000);

  const payload = base64Url(
    JSON.stringify({
      iss: `https://login.microsoftonline.com/${federatedTenantId}/v2.0`,
      aud: federatedAudience,
      tid: federatedTenantId,
      sub: "federated-subject",
      oid: "federated-device-object",
      upn: "device@contoso.com",
      // JOSE checks exp against the real clock; keep valid tokens far-future there.
      exp: Math.floor(NOW / 1000) + 365 * 24 * 60 * 60,
      nbf: now - 10,
      iat: now - 10,
      ...overrides,
    }),
  );

  const signingInput = `${header}.${payload}`;

  const signature = new Uint8Array(
    await crypto.subtle.sign(
      { name: "RSASSA-PKCS1-v1_5" },
      signer.privateKey,
      new TextEncoder().encode(signingInput),
    ),
  );

  return `${signingInput}.${base64Url(signature)}`;
};

const federatedSsoConfig = (organizationId: string) => ({
  organizationId,
  enabled: true,
  azureTenantId: federatedTenantId,
  autoProvision: true,
  requireMfa: false,
  createdAt: new Date("2024-01-01T00:00:00Z"),
  updatedAt: new Date("2024-01-01T00:00:00Z"),
});

const withKeyId = (signer: Awaited<ReturnType<typeof makeFederatedSigner>>, kid: string) => ({
  ...signer,
  jwks: {
    keys: signer.jwks.keys.map((key) => ({ ...key, kid })),
  },
});

describe("Windows enterprise backend", () => {
  it("discovers the OnPremise policy and enrollment services", async () => {
    const { backend } = await setup();

    const response = await run(
      backend.windowsDiscovery({
        requestVersion: "5.0",
        deviceType: "CIMClient_Windows",
        applicationVersion: "10.0",
        osEdition: 48,
        authPolicies: ["OnPremise"],
        mdmOrigin,
      }),
    );

    expect(response).toEqual({
      authPolicy: "OnPremise",
      enrollmentVersion: "4.0",
      enrollmentPolicyServiceUrl: `${origin}/mdm/windows/policy`,
      enrollmentServiceUrl: `${origin}/mdm/windows/enroll`,
    });
  });

  it("issues a short-lived policy and a verifiable enrollment token", async () => {
    const { backend } = await setup();
    const policy = await run(backend.getWindowsEnrollmentPolicy(""));

    expect(policy.minimalKeyLength).toBe("2048");
    expect(policy.certificateValidityPeriodSeconds).toBe("31536000");
    expect(policy.renewalPeriodSeconds).toBe("15552000");
    const verification = await verifyWindowsEnrollmentToken(policy.authToken, authSecret);
    expect(verification).not.toBeNull();
    expect(verification!.subject).toBeTruthy();
  });

  it("rejects forged Mattrax policy tokens but allows opaque or expired-but-verifiable tokens", async () => {
    const { backend } = await setup();
    // The WSTEP policy request carries an opaque client credential before any
    // Mattrax token exists; that first-enrollment path must keep working.
    await expect(
      run(backend.getWindowsEnrollmentPolicy("opaque-wstep-client-credential")),
    ).resolves.toMatchObject({ authToken: expect.stringMatching(WINDOWS_AUTH_TOKEN) });

    // A token in our format that fails signature verification is not a first
    // enrollment.
    const forged = await createWindowsEnrollmentToken("subject", "wrong-secret");
    await expect(run(backend.getWindowsEnrollmentPolicy(forged))).rejects.toMatchObject({
      _tag: "UnknownDevice" as const,
    });

    // An authentic token whose lifetime elapsed may start a fresh enrollment
    // subject, so a device that was offline for a while is not wedged.
    const expired = await createWindowsEnrollmentToken("subject", authSecret, {
      now: NOW - 2 * 60 * 60 * 1000,
    });

    const renewed = await run(backend.getWindowsEnrollmentPolicy(expired));
    const verification = await verifyWindowsEnrollmentToken(renewed.authToken, authSecret);
    expect(verification).not.toBeNull();
    expect(verification!.subject).not.toBe("subject");
  });

  it("enrolls a CSR, issues a client-auth certificate and creates a device", async () => {
    const { backend, db, ca } = await setup();
    const policy = await run(backend.getWindowsEnrollmentPolicy(""));
    const csr = await makeCsr();
    const result = await run(backend.windowsEnroll(enrollmentRequest(policy.authToken, csr)));

    expect(result.deviceId).toBe("device-1");
    expect(result.identityCertificate).toBe(ca.certPem);
    expect(result.providerId).toBe("Mattrax");
    expect(result.username).toBe("device-1");
    expect(result.secret).toBeTruthy();
    expect(result.signedCertificate).toContain("-----BEGIN CERTIFICATE-----");

    const certificate = await pemToCert(result.signedCertificate);
    expect(await certificate.verify(await pemToCert(ca.certPem))).toBe(true);
    expect(certificate.subject.typesAndValues[0].value.valueBlock.value).toBe("device-1");
    const extensionIds = certificate.extensions?.map((extension) => extension.extnID) ?? [];
    // ExtendedKeyUsage (clientAuth) and the Microsoft DeviceID extension.
    expect(extensionIds.filter((id) => id === "2.5.29.37")).toHaveLength(1);
    expect(extensionIds).toContain("1.3.6.1.4.1.311.66.1.0");

    const deviceExtension = certificate.extensions!.find(
      (extension) => extension.extnID === "1.3.6.1.4.1.311.66.1.0",
    )!;

    expect(new Uint8Array(deviceExtension.extnValue.valueBlock.valueHexView)).toEqual(
      new Uint8Array(new asn1js.Utf8String({ value: "device-1" }).toBER(false)),
    );

    const devices = dbRows(db, tableName(schema.device));
    expect(devices).toHaveLength(1);
    expect(devices[0]).toMatchObject({
      organizationId: "org-early",
      proto: "win",
      status: "enrolled",
      name: "DESKTOP-TEST",
      vendor: "Microsoft",
      dmIdentifier: "device-1",
    });

    // Linkage: the certificate must be recorded against the internal device
    // row id, not the Windows DeviceID, or revocation/health/renewal miss it.
    const certificates = dbRows(db, tableName(schema.scepIssuedCertificate));
    expect(certificates).toHaveLength(1);
    expect(certificates[0].deviceId).toBe(devices[0].id);
    expect(certificates[0].deviceId).not.toBe(devices[0].dmIdentifier);
    expect(certificates[0].organizationId).toBe("org-early");

    // Wide, positive ASN.1 serial from the CSR signer.
    const serialBytes = certificate.serialNumber.valueBlock.valueHexView;
    expect(serialBytes.byteLength).toBeGreaterThanOrEqual(8);
    expect(serialBytes[0] & 0x80).toBe(0);
  });

  it("rolls back a new device when the issued-certificate write fails", async () => {
    const { backend, db } = await setup();
    const policy = await run(backend.getWindowsEnrollmentPolicy(""));
    db.failInsertTable = tableName(schema.scepIssuedCertificate);

    await expect(
      run(backend.windowsEnroll(enrollmentRequest(policy.authToken, await makeCsr()))),
    ).rejects.toMatchObject({ _tag: "InternalServerError" });
    expect(dbRows(db, tableName(schema.device))).toEqual([]);
    expect(dbRows(db, tableName(schema.scepIssuedCertificate))).toEqual([]);
  });

  it("rolls back an existing device update when the issued-certificate write fails", async () => {
    const now = new Date("2024-03-01T00:00:00Z");
    const { backend, db } = await setup({
      devices: [
        {
          id: "existing",
          organizationId: "org-early",
          proto: "win",
          status: "pending",
          name: "ORIGINAL",
          dmIdentifier: "device-1",
          enrolledAt: now,
          lastSeenAt: now,
        },
      ],
      certificates: [issuedCertificateRow("a1b2c3", "existing")],
    });
    const policy = await run(backend.getWindowsEnrollmentPolicy(""));
    db.store[tableName(schema.autopilotDevice)] = [
      {
        __table: tableName(schema.autopilotDevice),
        organizationId: "org-early",
        serial: "DEVICE-1",
        enrollmentState: "enrolled",
        profileStatus: "assigned",
        createdAt: now,
        updatedAt: now,
      },
    ];
    db.failInsertTable = tableName(schema.scepIssuedCertificate);

    await expect(
      run(backend.windowsEnroll(enrollmentRequest(policy.authToken, await makeCsr()))),
    ).rejects.toMatchObject({ _tag: "InternalServerError" });
    expect(dbRows(db, tableName(schema.device))).toMatchObject([
      { id: "existing", status: "pending", name: "ORIGINAL" },
    ]);
    expect(dbRows(db, tableName(schema.scepIssuedCertificate))).toMatchObject([
      { serial: "a1b2c3", deviceId: "existing" },
    ]);
  });

  it("rejects a new Windows device when the plan device limit is reached", async () => {
    const now = new Date("2024-03-01T00:00:00Z");

    const { backend, db } = await setup({
      planLimits: parsePlanLimits(JSON.stringify({ free: { devices: 1 } })),
      devices: [
        {
          id: "existing",
          organizationId: "org-early",
          proto: "win",
          status: "enrolled",
          name: "EXISTING",
          dmIdentifier: "device-existing",
          enrolledAt: now,
          lastSeenAt: now,
        },
      ],
    });

    const policy = await run(backend.getWindowsEnrollmentPolicy(""));
    const csr = await makeCsr();
    await expect(
      run(backend.windowsEnroll(enrollmentRequest(policy.authToken, csr, "device-1"))),
    ).rejects.toMatchObject({ _tag: "UnknownDevice" as const });
    expect(dbRows(db, tableName(schema.device))).toHaveLength(1);
  });

  it("allows re-enrolling an existing Windows device above the plan limit", async () => {
    const now = new Date("2024-03-01T00:00:00Z");

    const { backend, db, ca } = await setup({
      planLimits: parsePlanLimits(JSON.stringify({ free: { devices: 1 } })),
      devices: [
        {
          id: "existing",
          organizationId: "org-early",
          proto: "win",
          status: "enrolled",
          name: "EXISTING",
          dmIdentifier: "device-existing",
          enrolledAt: now,
          lastSeenAt: now,
        },
      ],
    });
    const identity = await signTestIdentity(ca, "device-existing");
    db.store[tableName(schema.scepIssuedCertificate)] = [
      issuedCertificateRow(identity.serial, "existing"),
    ];

    const policy = await run(backend.getWindowsEnrollmentPolicy(""));
    const csr = await makeCsr();
    await expect(
      run(
        backend.windowsEnroll(
          enrollmentRequest(policy.authToken, csr, "device-existing", identity.proof),
        ),
      ),
    ).resolves.toMatchObject({ deviceId: "device-existing" });
    expect(dbRows(db, tableName(schema.device))).toHaveLength(1);
  });

  it("updates an existing device instead of inserting a duplicate", async () => {
    const { backend, db } = await setup();
    const policy = await run(backend.getWindowsEnrollmentPolicy(""));
    const first = await run(
      backend.windowsEnroll(enrollmentRequest(policy.authToken, await makeCsr("FIRST"))),
    );
    const firstSerial = Schema.decodeUnknownSync(Schema.String)(
      dbRows(db, tableName(schema.scepIssuedCertificate))[0].serial,
    );
    await run(
      backend.windowsEnroll(
        enrollmentRequest(policy.authToken, await makeCsr("SECOND"), "device-1", {
          identityCertificate: `O=Mattrax, OU=org-early, CN=device-1`,
          identityCertificateSerial: firstSerial,
          identityCertificateDerBase64: identityDerBase64(first.signedCertificate),
        }),
      ),
    );

    const devices = dbRows(db, tableName(schema.device));
    expect(devices).toHaveLength(1);
    expect(devices[0].name).toBe("DESKTOP-TEST");
    const certificates = dbRows(db, tableName(schema.scepIssuedCertificate));
    expect(certificates).toHaveLength(2);

    for (const certificate of certificates) expect(certificate.deviceId).toBe(devices[0].id);
    expect(certificates[0].serial).not.toBe(certificates[1].serial);
  });

  it("rejects renewal of an existing DeviceID without possession proof before signing", async () => {
    const now = new Date("2024-03-01T00:00:00Z");
    const { backend, db } = await setup({
      devices: [
        {
          id: "existing",
          organizationId: "org-early",
          proto: "win",
          status: "enrolled",
          name: "ORIGINAL",
          dmIdentifier: "device-1",
          enrolledAt: now,
          lastSeenAt: now,
        },
      ],
      certificates: [issuedCertificateRow("a1b2c3", "existing")],
    });
    const policy = await run(backend.getWindowsEnrollmentPolicy(""));

    await expect(
      run(
        backend.windowsEnroll({
          ...enrollmentRequest(policy.authToken, "not-a-csr"),
          // Caller-owned SOAP context must never be accepted as trusted proof.
          context: {
            DeviceID: "device-1",
            identityCertificateSerial: "a1b2c3",
          },
        }),
      ),
    ).rejects.toMatchObject({ _tag: "UnknownDevice" });
    expect(dbRows(db, tableName(schema.device))).toMatchObject([
      { id: "existing", name: "ORIGINAL", dmIdentifier: "device-1" },
    ]);
    expect(dbRows(db, tableName(schema.scepIssuedCertificate))).toHaveLength(1);
  });

  it("rejects a cross-device certificate serial before signing a renewal", async () => {
    const now = new Date("2024-03-01T00:00:00Z");
    const { backend, db, ca } = await setup({
      devices: [
        {
          id: "target",
          organizationId: "org-early",
          proto: "win",
          status: "enrolled",
          name: "TARGET",
          dmIdentifier: "device-1",
          enrolledAt: now,
          lastSeenAt: now,
        },
        {
          id: "other",
          organizationId: "org-early",
          proto: "win",
          status: "enrolled",
          name: "OTHER",
          dmIdentifier: "device-2",
          enrolledAt: now,
          lastSeenAt: now,
        },
      ],
    });
    const targetIdentity = await signTestIdentity(ca, "device-1");
    const otherIdentity = await signTestIdentity(ca, "device-2");
    db.store[tableName(schema.scepIssuedCertificate)] = [
      issuedCertificateRow(targetIdentity.serial, "target"),
      issuedCertificateRow(otherIdentity.serial, "other"),
    ];
    const policy = await run(backend.getWindowsEnrollmentPolicy(""));

    await expect(
      run(
        backend.windowsEnroll(
          enrollmentRequest(policy.authToken, "not-a-csr", "device-1", otherIdentity.proof),
        ),
      ),
    ).rejects.toMatchObject({ _tag: "UnknownDevice" });
    expect(dbRows(db, tableName(schema.scepIssuedCertificate))).toHaveLength(2);
  });

  it.each(["unknown", "revoked", "expired"] as const)(
    "rejects an %s renewal certificate before signing",
    async (state) => {
      const now = new Date("2024-03-01T00:00:00Z");
      const { backend, db, ca } = await setup({
        devices: [
          {
            id: "existing",
            organizationId: "org-early",
            proto: "win",
            status: "enrolled",
            name: "ORIGINAL",
            dmIdentifier: "device-1",
            enrolledAt: now,
            lastSeenAt: now,
          },
        ],
      });
      const identity = await signTestIdentity(ca, "device-1");
      const certificate = issuedCertificateRow(identity.serial, "existing");
      if (state === "revoked") certificate.revokedAt = now;
      if (state === "expired") certificate.notAfter = new Date(NOW - 1_000);
      db.store[tableName(schema.scepIssuedCertificate)] = [certificate];
      const policy = await run(backend.getWindowsEnrollmentPolicy(""));
      const proof =
        state === "unknown"
          ? { ...identity.proof, identityCertificateSerial: "f9f9f9" }
          : identity.proof;

      await expect(
        run(
          backend.windowsEnroll(
            enrollmentRequest(policy.authToken, "not-a-csr", "device-1", proof),
          ),
        ),
      ).rejects.toMatchObject({ _tag: "UnknownDevice" });
      expect(dbRows(db, tableName(schema.scepIssuedCertificate))).toHaveLength(1);
    },
  );

  it("renews an existing identity only with its active device certificate", async () => {
    const now = new Date("2024-03-01T00:00:00Z");
    const { backend, db, ca } = await setup({
      devices: [
        {
          id: "existing",
          organizationId: "org-early",
          proto: "win",
          status: "enrolled",
          name: "ORIGINAL",
          dmIdentifier: "device-1",
          enrolledAt: now,
          lastSeenAt: now,
        },
      ],
    });
    const identity = await signTestIdentity(ca, "device-1");
    db.store[tableName(schema.scepIssuedCertificate)] = [
      issuedCertificateRow(identity.serial, "existing"),
    ];
    const policy = await run(backend.getWindowsEnrollmentPolicy(""));
    const result = await run(
      backend.windowsEnroll(
        enrollmentRequest(policy.authToken, await makeCsr("RENEWED"), "device-1", identity.proof),
      ),
    );

    const certificate = await pemToCert(result.signedCertificate);
    expect(await certificate.verify(await pemToCert(ca.certPem))).toBe(true);
    expect(dbRows(db, tableName(schema.device))).toHaveLength(1);
    const certificates = dbRows(db, tableName(schema.scepIssuedCertificate));
    expect(certificates).toHaveLength(2);
    expect(certificates.every((row) => row.deviceId === "existing")).toBe(true);
    expect(certificates.map((row) => row.serial)).toContain(certificateSerialHex(certificate));
  });

  it("rejects forged and expired enrollment tokens", async () => {
    const { backend } = await setup();
    const csr = await makeCsr();

    await expect(
      run(backend.windowsEnroll(enrollmentRequest("forged.token.value", csr))),
    ).rejects.toMatchObject({ _tag: "UnknownDevice" as const });

    const expired = await createWindowsEnrollmentToken("subject", authSecret, {
      now: NOW - 2 * 60 * 60 * 1000,
    });

    await expect(run(backend.windowsEnroll(enrollmentRequest(expired, csr)))).rejects.toMatchObject(
      { _tag: "UnknownDevice" as const },
    );
  });

  it("verifies token expiry and tampering deterministically", async () => {
    const now = 1_700_000_000_000;

    const token = await createWindowsEnrollmentToken("subject", authSecret, {
      now,
      ttlSeconds: 60,
    });

    await expect(
      verifyWindowsEnrollmentToken(token, authSecret, { now, ttlSeconds: 60 }),
    ).resolves.toMatchObject({ subject: "subject" });
    await expect(
      verifyWindowsEnrollmentToken(token, authSecret, {
        now: now + 61_000,
        ttlSeconds: 60,
      }),
    ).resolves.toBeNull();
    await expect(
      verifyWindowsEnrollmentTokenDetailed(token, authSecret, {
        now: now + 61_000,
        ttlSeconds: 60,
      }),
    ).resolves.toEqual({ verification: null, expired: true });
    await expect(
      verifyWindowsEnrollmentTokenDetailed(`${token}tampered`, authSecret, { now }),
    ).resolves.toEqual({ verification: null, expired: false });
    await expect(
      verifyWindowsEnrollmentToken(`${token}tampered`, authSecret, { now }),
    ).resolves.toBeNull();
  });

  it("returns no commands for management check-in and updates lastSeenAt", async () => {
    const { backend, db } = await setup();
    const policy = await run(backend.getWindowsEnrollmentPolicy(""));
    await run(backend.windowsEnroll(enrollmentRequest(policy.authToken, await makeCsr())));
    suppressInventory(db);

    const old = new Date("2020-01-01T00:00:00Z");
    db.store[tableName(schema.device)][0].lastSeenAt = old;

    const response = await run(
      backend.windowsManagementCheckin(
        { deviceId: "device-1", mdmOrigin },
        {
          sessionID: "1",
          msgID: "1",
          source: "device-1",
          target: origin,
          statuses: [],
          alerts: [],
        },
      ),
    );

    expect(response).toEqual({ commands: [] });
    const device = db.store[tableName(schema.device)][0];
    expect(dateValue(device.lastSeenAt).getTime()).toBeGreaterThan(old.getTime());
  });

  it("does not deliver a Win32 agent command over SyncML", async () => {
    const { backend, db } = await setup();
    const policy = await run(backend.getWindowsEnrollmentPolicy(""));
    await run(backend.windowsEnroll(enrollmentRequest(policy.authToken, await makeCsr())));
    suppressInventory(db);

    const now = new Date();
    const commands = (db.store[tableName(schema.deviceCommand)] ??= []);
    commands.push({
      id: "win32-command-1",
      organizationId: "org-early",
      deviceId: "device-1",
      requestType: "WindowsWin32Install",
      payload: { kind: "install", applicationId: "app-1" },
      userId: null,
      status: "queued",
      dedupeKey: "win32-dedupe",
      expiresAt: new Date(now.getTime() + 60 * 60 * 1000),
      resultStatus: null,
      resultDetail: null,
      createdAt: now,
      updatedAt: now,
    });

    const response = await run(
      backend.windowsManagementCheckin(
        { deviceId: "device-1", mdmOrigin },
        {
          sessionID: "1",
          msgID: "1",
          source: "device-1",
          target: origin,
          statuses: [],
          alerts: [],
        },
      ),
    );

    expect(
      response.commands.some(
        (command) =>
          command.locURI?.includes("Win32") ||
          command.cmdID === "win32-command-1",
      ),
    ).toBe(false);

    const [row] = db.store[tableName(schema.deviceCommand)].filter(
      (command) => command.id === "win32-command-1",
    );
    expect(row).toMatchObject({ status: "queued" });
  });

  it("requests inventory on the first check-in and throttles repeats", async () => {
    const { backend, db } = await setup();
    const policy = await run(backend.getWindowsEnrollmentPolicy(""));
    await run(backend.windowsEnroll(enrollmentRequest(policy.authToken, await makeCsr())));

    const checkin = () =>
      run(
        backend.windowsManagementCheckin(
          { deviceId: "device-1", mdmOrigin },
          {
            sessionID: "1",
            msgID: "1",
            source: "device-1",
            target: origin,
            statuses: [],
            alerts: [],
          },
        ),
      );

    const first = await checkin();
    const gets = first.commands.filter((command) => command.kind === "Get");

    expect(gets).toHaveLength(
      WINDOWS_INVENTORY_REQUESTS.length + WINDOWS_APPLICATION_INVENTORY_REQUESTS.length,
    );
    expect(gets.map((command) => command.locURI)).toContain(
      WINDOWS_APPLICATION_INVENTORY_URI.win32,
    );
    expect(gets.map((command) => command.locURI)).toContain(WINDOWS_INVENTORY_URI.osVersion);
    expect(gets.map((command) => command.locURI)).toContain(WINDOWS_INVENTORY_URI.serial);
    expect(gets.map((command) => command.locURI)).toContain(WINDOWS_INVENTORY_URI.model);
    expect(dateValue(db.store[tableName(schema.device)][0].inventoryRequestedAt)).toBeInstanceOf(
      Date,
    );
    expect(dateValue(db.store[tableName(schema.device)][0].applicationsRequestedAt)).toBeInstanceOf(
      Date,
    );

    // The same check-in cycle must not re-ask. Only a report (or the refresh
    // interval) can make inventory due again.
    expect((await checkin()).commands).toEqual([]);
  });

  it("applies a SyncML Results report to the device row", async () => {
    const { backend, db } = await setup();
    const policy = await run(backend.getWindowsEnrollmentPolicy(""));
    await run(backend.windowsEnroll(enrollmentRequest(policy.authToken, await makeCsr())));

    const results = [
      {
        cmdID: "3",
        msgRef: "1",
        cmdRef: "windows-inventory-os-version",
        items: [
          {
            source: { locURI: WINDOWS_INVENTORY_URI.osVersion },
            data: "10.0.19045.3803",
          },
        ],
      },
      {
        cmdID: "4",
        msgRef: "1",
        // No Source: the stable inventory command id identifies the URI.
        cmdRef: "windows-inventory-serial",
        items: [{ data: "SERIAL-123" }],
      },
      {
        cmdID: "5",
        msgRef: "1",
        cmdRef: "windows-inventory-device-name",
        items: [{ source: { locURI: WINDOWS_INVENTORY_URI.deviceName }, data: "DESKTOP-ABC" }],
      },
      {
        cmdID: "6",
        msgRef: "1",
        cmdRef: "windows-inventory-model",
        items: [{ source: { locURI: WINDOWS_INVENTORY_URI.model }, data: "Surface Laptop 5" }],
      },
      {
        cmdID: "7",
        msgRef: "1",
        cmdRef: "windows-inventory-system-sku",
        items: [{ source: { locURI: WINDOWS_INVENTORY_URI.systemSKU }, data: "Surface_Laptop_5" }],
      },
      {
        cmdID: "8",
        msgRef: "1",
        cmdRef: "windows-inventory-os-platform",
        items: [{ source: { locURI: WINDOWS_INVENTORY_URI.osPlatform }, data: "Windows 11 Pro" }],
      },
      {
        cmdID: "9",
        msgRef: "1",
        cmdRef: "windows-inventory-total-storage",
        items: [{ source: { locURI: WINDOWS_INVENTORY_URI.totalStorage }, data: "512000" }],
      },
      {
        cmdID: "10",
        msgRef: "1",
        cmdRef: "windows-inventory-free-storage",
        items: [{ source: { locURI: WINDOWS_INVENTORY_URI.freeStorage }, data: "128000" }],
      },
    ];

    const response = await run(
      backend.windowsManagementCheckin(
        { deviceId: "device-1", mdmOrigin },
        {
          sessionID: "1",
          msgID: "1",
          source: "device-1",
          target: origin,
          statuses: [],
          alerts: [],
          results,
        },
      ),
    );

    // The report satisfies the DevDetail cadence guard, but the installed
    // application inventory is still due because this report carried none.
    expect(response.commands.map((command) => command.cmdID)).toEqual(
      WINDOWS_APPLICATION_INVENTORY_REQUESTS.map((request) => request.cmdID),
    );

    const device = dbRows(db, tableName(schema.device))[0];
    expect(device).toMatchObject({
      model: "Surface Laptop 5",
      modelIdentifier: "Surface_Laptop_5",
      serial: "SERIAL-123",
      osEdition: "Windows 11 Pro",
      osVersion: "10.0.19045",
      osBuild: "19045.3803",
      diskTotal: String(512000 * 1024 * 1024),
      diskUsed: String((512000 - 128000) * 1024 * 1024),
    });
    // Enrollment supplied a human name, so the inventory one must not replace it.
    expect(device.name).toBe("DESKTOP-TEST");
    expect(dateValue(device.inventoryUpdatedAt)).toBeInstanceOf(Date);
  });

  it("stores the installed-application inventory reported by a device", async () => {
    const { backend, db } = await setup();
    const policy = await run(backend.getWindowsEnrollmentPolicy(""));
    await run(backend.windowsEnroll(enrollmentRequest(policy.authToken, await makeCsr())));

    const win32 = (key: string, field: string, value: string) => ({
      source: {
        locURI: `./Vendor/MSFT/Win32AppInventory/Win32InstalledProgram/InstalledProgram/${key}/${field}`,
      },
      data: value,
    });

    const response = await run(
      backend.windowsManagementCheckin(
        { deviceId: "device-1", mdmOrigin },
        {
          sessionID: "1",
          msgID: "1",
          source: "device-1",
          target: origin,
          statuses: [],
          alerts: [],
          results: [
            {
              cmdID: "11",
              msgRef: "1",
              cmdRef: "windows-app-inventory-win32",
              items: [
                win32("Google Chrome", "Name", "Google Chrome"),
                win32("Google Chrome", "Version", "131.0.6778.86"),
                win32("Google Chrome", "Publisher", "Google LLC"),
                win32("Google Chrome", "RegKey", "Google Chrome"),
              ],
            },
            {
              cmdID: "12",
              msgRef: "1",
              cmdRef: "windows-app-inventory-msi",
              items: [
                {
                  source: {
                    locURI:
                      "./Device/Vendor/MSFT/EnterpriseDesktopAppManagement/MSI/COMPANY-APP/Name",
                  },
                  data: "Contoso Client",
                },
                {
                  source: {
                    locURI:
                      "./Device/Vendor/MSFT/EnterpriseDesktopAppManagement/MSI/COMPANY-APP/Status",
                  },
                  data: "70",
                },
              ],
            },
          ],
        },
      ),
    );

    const applications = dbRows(db, tableName(schema.deviceApplication));
    expect(applications).toHaveLength(2);
    expect(
      applications
        .map((row) => row.bundleId)
        .sort((left: any, right: any) => String(left).localeCompare(String(right))),
    ).toEqual(["COMPANY-APP", "Google Chrome"]);
    expect(applications.find((row) => row.bundleId === "Google Chrome")).toMatchObject({
      name: "Google Chrome",
      version: "131.0.6778.86",
      publisher: "Google LLC",
      isManaged: false,
    });
    expect(applications.find((row) => row.bundleId === "COMPANY-APP")).toMatchObject({
      name: "Contoso Client",
      isManaged: true,
    });

    const device = dbRows(db, tableName(schema.device))[0];
    expect(dateValue(device.applicationsUpdatedAt)).toBeInstanceOf(Date);
    // The app inventory was just reported, so it is not requested again.
    expect(response.commands.filter((command) => command.locURI?.includes("AppInventory"))).toEqual(
      [],
    );
  });

  it("fills an enrollment placeholder name from inventory", async () => {
    const { backend, db } = await setup();
    const policy = await run(backend.getWindowsEnrollmentPolicy(""));
    await run(backend.windowsEnroll(enrollmentRequest(policy.authToken, await makeCsr())));
    db.store[tableName(schema.device)][0].name = "device-1";

    await run(
      backend.windowsManagementCheckin(
        { deviceId: "device-1", mdmOrigin },
        {
          sessionID: "1",
          msgID: "1",
          source: "device-1",
          target: origin,
          statuses: [],
          alerts: [],
          results: [
            {
              cmdID: "3",
              msgRef: "1",
              cmdRef: "windows-inventory-device-name",
              items: [
                { source: { locURI: WINDOWS_INVENTORY_URI.deviceName }, data: "DESKTOP-ABC" },
              ],
            },
          ],
        },
      ),
    );

    expect(dbRows(db, tableName(schema.device))[0].name).toBe("DESKTOP-ABC");
  });

  it("does not reuse another device's serial", async () => {
    const now = new Date("2024-01-01T00:00:00Z");

    const { backend, db } = await setup({
      devices: [
        {
          id: "existing",
          organizationId: "org-early",
          proto: "win",
          status: "enrolled",
          name: "EXISTING",
          serial: "SERIAL-123",
          dmIdentifier: "device-existing",
          enrolledAt: now,
          lastSeenAt: now,
        },
      ],
    });

    const policy = await run(backend.getWindowsEnrollmentPolicy(""));
    await run(backend.windowsEnroll(enrollmentRequest(policy.authToken, await makeCsr())));

    await run(
      backend.windowsManagementCheckin(
        { deviceId: "device-1", mdmOrigin },
        {
          sessionID: "1",
          msgID: "1",
          source: "device-1",
          target: origin,
          statuses: [],
          alerts: [],
          results: [
            {
              cmdID: "3",
              msgRef: "1",
              cmdRef: "windows-inventory-serial",
              items: [{ source: { locURI: WINDOWS_INVENTORY_URI.serial }, data: "SERIAL-123" }],
            },
          ],
        },
      ),
    );

    const enrolled = dbRows(db, tableName(schema.device)).find((row) => row.id !== "existing")!;
    expect(enrolled.serial ?? null).toBeNull();
  });

  it("requires a matching client certificate when configured", async () => {
    const { backend, db } = await setup({ requireDeviceIdentity: true });
    const policy = await run(backend.getWindowsEnrollmentPolicy(""));
    const enrolled = await run(
      backend.windowsEnroll(enrollmentRequest(policy.authToken, await makeCsr())),
    );
    suppressInventory(db);

    await expect(
      run(
        backend.windowsManagementCheckin(
          { deviceId: "device-1", mdmOrigin },
          {
            sessionID: "1",
            msgID: "1",
            source: "device-1",
            target: origin,
            statuses: [],
            alerts: [],
          },
        ),
      ),
    ).rejects.toBeInstanceOf(UnknownDevice);

    const certificate = dbRows(db, tableName(schema.scepIssuedCertificate))[0];
    const identityCertificateDerBase64 = identityDerBase64(enrolled.signedCertificate);
    const scope = {
      deviceId: "device-1",
      identityCertificate: "O=Mattrax, OU=org-early, CN=device-1",
      identityCertificateSerial: Schema.decodeUnknownSync(Schema.String)(certificate.serial),
      identityCertificateDerBase64,
      mdmOrigin,
    };
    const managementRequest = {
      sessionID: "1",
      msgID: "1",
      source: "device-1",
      target: origin,
      statuses: [],
      alerts: [],
    };

    await expect(
      run(
        backend.windowsManagementCheckin(
          { ...scope, identityCertificateDerBase64: undefined },
          managementRequest,
        ),
      ),
    ).rejects.toBeInstanceOf(UnknownDevice);

    const tamperedDer = new Uint8Array(pemDecode("CERTIFICATE", enrolled.signedCertificate));
    tamperedDer[0] ^= 1;
    await expect(
      run(
        backend.windowsManagementCheckin(
          { ...scope, identityCertificateDerBase64: arrayBufferToBase64(tamperedDer.buffer) },
          managementRequest,
        ),
      ),
    ).rejects.toBeInstanceOf(UnknownDevice);

    const response = await run(backend.windowsManagementCheckin(scope, managementRequest));

    expect(response.commands).toEqual([]);
  });

  it("rejects management check-in from an unknown device", async () => {
    const { backend } = await setup();
    await expect(
      run(
        backend.windowsManagementCheckin(
          { deviceId: "missing", mdmOrigin },
          {
            sessionID: "1",
            msgID: "1",
            source: "missing",
            target: origin,
            statuses: [],
            alerts: [],
          },
        ),
      ),
    ).rejects.toMatchObject({ _tag: "UnknownDevice" as const });
  });

  it("upserts on Enrolled and touches the device on CommandResult", async () => {
    const { backend, db } = await setup();
    await run(
      backend.windowsDeviceEvent(
        { deviceId: "device-2", mdmOrigin },
        {
          _tag: "Enrolled" as const,
          deviceId: "device-2",
        },
      ),
    );

    const devices = dbRows(db, tableName(schema.device));
    expect(devices).toHaveLength(1);
    expect(devices[0]).toMatchObject({
      proto: "win",
      status: "enrolled",
      dmIdentifier: "device-2",
    });

    const old = new Date("2020-01-01T00:00:00Z");
    db.store[tableName(schema.device)][0].lastSeenAt = old;
    await run(
      backend.windowsDeviceEvent(
        { deviceId: "device-2", mdmOrigin },
        { _tag: "CommandResult" as const, deviceId: "device-2", status: "200" },
      ),
    );
    expect(dateValue(db.store[tableName(schema.device)][0].lastSeenAt).getTime()).toBeGreaterThan(
      old.getTime(),
    );
  });

  it("pins Windows devices to a configured tenant", async () => {
    const { backend, db } = await setup({ windowsOrganizationId: "org-late" });
    const policy = await run(backend.getWindowsEnrollmentPolicy(""));
    await run(backend.windowsEnroll(enrollmentRequest(policy.authToken, await makeCsr())));

    expect(dbRows(db, tableName(schema.device))[0].organizationId).toBe("org-late");
  });

  it("fails closed when neither a tenant token nor a pin is present", async () => {
    const { backend } = await setup({ windowsOrganizationId: null });
    await expect(
      run(
        backend.windowsDiscovery({
          requestVersion: "5.0",
          deviceType: "CIMClient_Windows",
          applicationVersion: "10.0",
          osEdition: 48,
          authPolicies: ["OnPremise"],
          mdmOrigin,
        }),
      ),
    ).rejects.toMatchObject({ _tag: "UnknownDevice" as const });
  });
});

describe("Windows tenant enrollment tokens", () => {
  it("creates a verifiable token that expires", async () => {
    const now = 1_700_000_000_000;

    const token = await createWindowsTenantToken("org-late", authSecret, {
      now,
      ttlSeconds: 60,
    });

    await expect(verifyWindowsTenantToken(token, authSecret, { now })).resolves.toMatchObject({
      organizationId: "org-late",
    });
    const expiresAt = windowsTenantTokenExpiresAt(token);
    expect(expiresAt?.getTime()).toBe(now + 60_000);
    await expect(
      verifyWindowsTenantToken(token, authSecret, { now: now + 61_000 }),
    ).resolves.toBeNull();
    await expect(
      verifyWindowsTenantTokenDetailed(token, authSecret, { now: now + 61_000 }),
    ).resolves.toEqual({ verification: null, expired: true });
  });

  it("rejects tampered and wrong-secret tokens", async () => {
    const now = 1_700_000_000_000;
    const token = await createWindowsTenantToken("org-late", authSecret, { now });
    await expect(
      verifyWindowsTenantToken(`${token}tampered`, authSecret, { now }),
    ).resolves.toBeNull();
    await expect(verifyWindowsTenantToken(token, "wrong-secret", { now })).resolves.toBeNull();
    // Swapping the encoded organization must invalidate the signature.
    const parts = token.split(".");
    const other = (await createWindowsTenantToken("org-early", authSecret, { now })).split(".");
    const swapped = [parts[0], other[1], parts[2], parts[3], parts[4]].join(".");
    await expect(verifyWindowsTenantToken(swapped, authSecret, { now })).resolves.toBeNull();
  });

  it("routes discovery, policy and enrollment to the token's tenant", async () => {
    const { backend, db } = await setup({ windowsOrganizationId: null });
    const token = await createWindowsTenantToken("org-late", authSecret);
    const encoded = encodeURIComponent(token);

    const discovery = await run(
      backend.windowsDiscovery({
        requestVersion: "5.0",
        deviceType: "CIMClient_Windows",
        applicationVersion: "10.0",
        osEdition: 48,
        authPolicies: ["OnPremise"],
        mdmOrigin,
        tenantToken: token,
      }),
    );

    expect(discovery.enrollmentPolicyServiceUrl).toBe(
      `${origin}/mdm/windows/policy?tenant=${encoded}`,
    );
    expect(discovery.enrollmentServiceUrl).toBe(`${origin}/mdm/windows/enroll?tenant=${encoded}`);

    const policy = await run(backend.getWindowsEnrollmentPolicy("", { tenantToken: token }));
    await run(
      backend.windowsEnroll({
        ...enrollmentRequest(policy.authToken, await makeCsr()),
        tenantToken: token,
      }),
    );
    expect(dbRows(db, tableName(schema.device))[0].organizationId).toBe("org-late");
  });

  it("removes a previous tenant's Windows device when the same DeviceID enrolls", async () => {
    const now = new Date("2024-03-01T00:00:00Z");

    const { backend, db } = await setup({
      windowsOrganizationId: null,
      devices: [
        {
          id: "old-tenant-device",
          organizationId: "org-late",
          proto: "win",
          status: "enrolled",
          name: "OLD DEVICE",
          dmIdentifier: "device-1",
          enrolledAt: now,
          lastSeenAt: now,
        },
      ],
    });

    db.store[tableName(schema.autopilotDevice)] = [
      {
        __table: tableName(schema.autopilotDevice),
        organizationId: "org-early",
        serial: "DEVICE-1",
        enrollmentState: "enrolled",
        profileStatus: "assigned",
        createdAt: now,
        updatedAt: now,
      },
    ];
    db.store[tableName(schema.deviceCommand)] = [
      {
        __table: tableName(schema.deviceCommand),
        id: "old-command",
        organizationId: "org-late",
        deviceId: "old-tenant-device",
        requestType: "DeviceInformation",
        payload: {},
        status: "queued",
        createdAt: now,
        updatedAt: now,
      },
    ];
    db.store[tableName(schema.groupDevice)] = [
      {
        __table: tableName(schema.groupDevice),
        groupId: "old-group",
        deviceId: "old-tenant-device",
      },
    ];

    const token = await createWindowsTenantToken("org-early", authSecret);
    const policy = await run(backend.getWindowsEnrollmentPolicy("", { tenantToken: token }));
    await run(
      backend.windowsEnroll({
        ...enrollmentRequest(policy.authToken, await makeCsr(), "device-1"),
        tenantToken: token,
      }),
    );

    const devices = dbRows(db, tableName(schema.device));
    expect(devices).toHaveLength(1);
    expect(devices[0]).toMatchObject({
      organizationId: "org-early",
      dmIdentifier: "device-1",
    });
    expect(dbRows(db, tableName(schema.deviceCommand))).toEqual([]);
    expect(dbRows(db, tableName(schema.groupDevice))).toEqual([]);
  });

  it("leaves a previous tenant's Windows device when there is no Autopilot proof", async () => {
    const now = new Date("2024-03-01T00:00:00Z");

    const { backend, db } = await setup({
      windowsOrganizationId: null,
      devices: [
        {
          id: "old-tenant-device",
          organizationId: "org-late",
          proto: "win",
          status: "enrolled",
          name: "OLD DEVICE",
          dmIdentifier: "device-1",
          enrolledAt: now,
          lastSeenAt: now,
        },
      ],
    });

    const token = await createWindowsTenantToken("org-early", authSecret);
    const policy = await run(backend.getWindowsEnrollmentPolicy("", { tenantToken: token }));
    await run(
      backend.windowsEnroll({
        ...enrollmentRequest(policy.authToken, await makeCsr(), "device-1"),
        tenantToken: token,
      }),
    );

    const devices = dbRows(db, tableName(schema.device));
    expect(devices).toHaveLength(2);
    expect(devices.find((row) => row.id === "old-tenant-device")).toMatchObject({
      organizationId: "org-late",
      dmIdentifier: "device-1",
    });
    expect(devices.find((row) => row.organizationId === "org-early")).toMatchObject({
      dmIdentifier: "device-1",
    });
  });

  it("rejects a WSTEP token issued to another tenant", async () => {
    const { backend } = await setup({ windowsOrganizationId: null });
    const lateToken = await createWindowsTenantToken("org-late", authSecret);
    const earlyToken = await createWindowsTenantToken("org-early", authSecret);
    const policy = await run(backend.getWindowsEnrollmentPolicy("", { tenantToken: lateToken }));

    await expect(
      run(
        backend.windowsEnroll({
          ...enrollmentRequest(policy.authToken, await makeCsr()),
          tenantToken: earlyToken,
        }),
      ),
    ).rejects.toMatchObject({ _tag: "UnknownDevice" as const });

    // Replaying the late tenant's WSTEP token through the early tenant's
    // policy endpoint must also fail.
    await expect(
      run(backend.getWindowsEnrollmentPolicy(policy.authToken, { tenantToken: earlyToken })),
    ).rejects.toMatchObject({ _tag: "UnknownDevice" as const });
  });

  it("rejects a tenant token that disagrees with the client certificate", async () => {
    const { backend, db } = await setup({ requireDeviceIdentity: true });
    const policy = await run(backend.getWindowsEnrollmentPolicy(""));
    const enrolled = await run(
      backend.windowsEnroll(enrollmentRequest(policy.authToken, await makeCsr())),
    );
    const certificate = dbRows(db, tableName(schema.scepIssuedCertificate))[0];

    const lateToken = await createWindowsTenantToken("org-late", authSecret);
    await expect(
      run(
        backend.windowsManagementCheckin(
          {
            deviceId: "device-1",
            identityCertificate: "O=Mattrax, OU=org-early, CN=device-1",
            identityCertificateSerial: Schema.decodeUnknownSync(Schema.String)(certificate.serial),
            identityCertificateDerBase64: identityDerBase64(enrolled.signedCertificate),
            tenantToken: lateToken,
            mdmOrigin,
          },
          {
            sessionID: "1",
            msgID: "1",
            source: "device-1",
            target: origin,
            statuses: [],
            alerts: [],
          },
        ),
      ),
    ).rejects.toMatchObject({ _tag: "UnknownDevice" as const });
  });
});

describe("Windows identity lifecycle", () => {
  it("parses escaped and multi-valued certificate subjects without regex ambiguity", () => {
    expect(certificateAttribute(String.raw`CN=DESKTOP\,ONE+OU=org-early,O=Mattrax`, "CN")).toBe(
      "DESKTOP,ONE",
    );
    expect(certificateAttribute(String.raw`CN=DESKTOP\,ONE+OU=org-early,O=Mattrax`, "OU")).toBe(
      "org-early",
    );
    expect(certificateAttribute("CN=DESKTOP%5C%2CONE%2COU%3Dorg-early", "OU")).toBe("org-early");
    expect(certificateAttribute("OU=one,OU=two,CN=device", "OU")).toBeNull();
    expect(certificateAttribute("not a distinguished name", "OU")).toBeNull();
  });

  const checkin = (backend: Awaited<ReturnType<typeof setup>>["backend"], scope: any) =>
    run(
      backend.windowsManagementCheckin(scope, {
        sessionID: "1",
        msgID: "1",
        source: scope.deviceId,
        target: origin,
        statuses: [],
        alerts: [],
      }),
    );

  it("rejects a revoked identity certificate serial and accepts an active one", async () => {
    const { backend, db } = await setup({ requireDeviceIdentity: true });
    const policy = await run(backend.getWindowsEnrollmentPolicy(""));
    const enrolled = await run(
      backend.windowsEnroll(enrollmentRequest(policy.authToken, await makeCsr())),
    );
    suppressInventory(db);

    const certificate = dbRows(db, tableName(schema.scepIssuedCertificate))[0];
    const storedCertificate = db.store[tableName(schema.scepIssuedCertificate)][0];

    const scope = {
      deviceId: "device-1",
      identityCertificate: "O=Mattrax, OU=org-early, CN=device-1",
      identityCertificateSerial: Schema.decodeUnknownSync(Schema.String)(certificate.serial),
      identityCertificateDerBase64: identityDerBase64(enrolled.signedCertificate),
      mdmOrigin,
    };

    await expect(checkin(backend, scope)).resolves.toEqual({ commands: [] });

    // A management URL token expires long before the device certificate; the
    // certificate OU must keep the device checking in.
    const expiredToken = await createWindowsTenantToken("org-early", authSecret, {
      now: NOW - 8 * 24 * 60 * 60 * 1000,
    });

    await expect(checkin(backend, { ...scope, tenantToken: expiredToken })).resolves.toEqual({
      commands: [],
    });

    storedCertificate.revokedAt = new Date(NOW);
    await expect(checkin(backend, scope)).rejects.toMatchObject({ _tag: "UnknownDevice" as const });

    storedCertificate.revokedAt = null;
    const notAfter = storedCertificate.notAfter;
    storedCertificate.notAfter = new Date(NOW - 1_000);
    await expect(checkin(backend, scope)).rejects.toMatchObject({ _tag: "UnknownDevice" as const });
    storedCertificate.notAfter = notAfter;

    await expect(
      checkin(backend, { ...scope, identityCertificateSerial: "f9f9f9" }),
    ).rejects.toMatchObject({ _tag: "UnknownDevice" as const });
    await expect(
      checkin(backend, { ...scope, identityCertificateSerial: undefined }),
    ).rejects.toMatchObject({ _tag: "UnknownDevice" as const });
    await expect(checkin(backend, scope)).resolves.toEqual({ commands: [] });
  });

  it.each(["autopilot", "pre-registration", "foreign-autopilot", "none"] as const)(
    "reclaims an unenrolled Windows row only with legitimate arrival proof (%s)",
    async (proof) => {
      const { backend, db } = await setup();
      const policy = await run(backend.getWindowsEnrollmentPolicy(""));
      await run(backend.windowsEnroll(enrollmentRequest(policy.authToken, await makeCsr())));
      suppressInventory(db);

      await run(
        backend.windowsManagementCheckin(
          { deviceId: "device-1", mdmOrigin },
          {
            sessionID: "1",
            msgID: "1",
            source: "device-1",
            target: origin,
            statuses: [],
            alerts: [{ cmdID: "9", data: "1226" }],
          },
        ),
      );

      const device = dbRows(db, tableName(schema.device))[0];
      const [oldCertificate] = dbRows(db, tableName(schema.scepIssuedCertificate));
      expect(device.status).toBe("unenrolled");
      expect(oldCertificate.revokedAt).toBeInstanceOf(Date);

      if (proof === "autopilot") {
        db.store[tableName(schema.autopilotDevice)] = [
          {
            __table: tableName(schema.autopilotDevice),
            organizationId: "org-early",
            serial: "DEVICE-1",
            enrollmentState: "enrolled",
            profileStatus: "assigned",
            createdAt: new Date(NOW),
            updatedAt: new Date(NOW),
          },
        ];
      } else if (proof === "pre-registration") {
        db.store[tableName(schema.devicePreRegistration)] = [
          {
            __table: tableName(schema.devicePreRegistration),
            id: "pre-registration-1",
            organizationId: "org-early",
            serial: "device-1",
            createdAt: new Date(NOW),
            updatedAt: new Date(NOW),
          },
        ];
      } else if (proof === "foreign-autopilot") {
        db.store[tableName(schema.autopilotDevice)] = [
          {
            __table: tableName(schema.autopilotDevice),
            organizationId: "org-late",
            serial: "DEVICE-1",
            enrollmentState: "enrolled",
            profileStatus: "assigned",
            createdAt: new Date(NOW),
            updatedAt: new Date(NOW),
          },
        ];
      }

      if (proof === "foreign-autopilot" || proof === "none") {
        await expect(
          run(backend.windowsEnroll(enrollmentRequest(policy.authToken, "not-a-csr"))),
        ).rejects.toMatchObject({ _tag: "UnknownDevice" });
        expect(dbRows(db, tableName(schema.device))).toMatchObject([
          { id: device.id, status: "unenrolled" },
        ]);
        expect(dbRows(db, tableName(schema.scepIssuedCertificate))).toHaveLength(1);

        return;
      }

      const result = await run(
        backend.windowsEnroll(enrollmentRequest(policy.authToken, await makeCsr("RE-ENROLLED"))),
      );
      expect(result.deviceId).toBe("device-1");
      expect(dbRows(db, tableName(schema.device))).toMatchObject([
        { id: device.id, status: "enrolled", name: "DESKTOP-TEST" },
      ]);
      const certificates = dbRows(db, tableName(schema.scepIssuedCertificate));
      expect(certificates).toHaveLength(2);
      expect(
        certificates.find((row) => row.serial === oldCertificate.serial)?.revokedAt,
      ).toBeInstanceOf(Date);
      const renewedCertificate = certificates.find((row) => row.serial !== oldCertificate.serial);
      expect(renewedCertificate?.deviceId).toBe(device.id);
      expect(renewedCertificate?.revokedAt ?? null).toBeNull();
    },
  );

  it("binds Windows identity to the asserted tenant's CA, not issuer DN alone", async () => {
    const now = new Date("2024-03-01T00:00:00Z");
    const { backend, db, ca, lateCa } = await setup({
      includeLateCa: true,
      requireDeviceIdentity: true,
      devices: [
        {
          id: "target-b",
          organizationId: "org-late",
          proto: "win",
          status: "enrolled",
          name: "TARGET B",
          dmIdentifier: "device-b",
          enrolledAt: now,
          lastSeenAt: now,
        },
      ],
    });
    if (!lateCa) throw new Error("missing tenant B test CA");

    const forgedIdentity = await signTestIdentity(ca, "device-b", "org-late");
    const validIdentity = await signTestIdentity(lateCa, "device-b", "org-late");
    db.store[tableName(schema.scepIssuedCertificate)] = [
      issuedCertificateRow(forgedIdentity.serial, "target-b", { organizationId: "org-late" }),
    ];
    suppressInventory(db);

    await expect(
      checkin(backend, { deviceId: "device-b", ...forgedIdentity.proof, mdmOrigin }),
    ).rejects.toMatchObject({ _tag: "UnknownDevice" });

    const tenantToken = await createWindowsTenantToken("org-late", authSecret);
    const policy = await run(backend.getWindowsEnrollmentPolicy("", { tenantToken }));
    await expect(
      run(
        backend.windowsEnroll({
          ...enrollmentRequest(policy.authToken, "not-a-csr", "device-b", forgedIdentity.proof),
          tenantToken,
        }),
      ),
    ).rejects.toMatchObject({ _tag: "UnknownDevice" });

    db.store[tableName(schema.scepIssuedCertificate)] = [
      issuedCertificateRow(validIdentity.serial, "target-b", { organizationId: "org-late" }),
    ];
    await expect(
      checkin(backend, { deviceId: "device-b", ...validIdentity.proof, mdmOrigin }),
    ).resolves.toEqual({ commands: [] });
    await expect(
      run(
        backend.windowsEnroll({
          ...enrollmentRequest(
            policy.authToken,
            await makeCsr("RENEWED B"),
            "device-b",
            validIdentity.proof,
          ),
          tenantToken,
        }),
      ),
    ).resolves.toMatchObject({ deviceId: "device-b" });
  });

  it("accepts an unexpired retired tenant CA anchor and rejects it after trustUntil", async () => {
    const now = new Date("2024-03-01T00:00:00Z");
    const { backend, db } = await setup({
      requireDeviceIdentity: true,
      devices: [
        {
          id: "target",
          organizationId: "org-early",
          proto: "win",
          status: "enrolled",
          name: "TARGET",
          dmIdentifier: "device-1",
          enrolledAt: now,
          lastSeenAt: now,
        },
      ],
    });
    const retiredCa = await makeCa();
    const identity = await signTestIdentity(retiredCa, "device-1");
    const description = await run(describeScepCa(retiredCa.certPem));
    const trustTable = tableName(schema.scepCaTrust);
    const trustRow = {
      __table: trustTable,
      id: "retired-ca-1",
      organizationId: "org-early",
      certPem: retiredCa.certPem,
      fingerprintSha256: description.fingerprintSha256,
      source: "generated",
      retiredAt: now,
      trustUntil: FUTURE,
      createdAt: now,
    };
    db.store[trustTable] = [trustRow];
    db.store[tableName(schema.scepIssuedCertificate)] = [
      issuedCertificateRow(identity.serial, "target"),
    ];
    suppressInventory(db);

    await expect(
      checkin(backend, { deviceId: "device-1", ...identity.proof, mdmOrigin }),
    ).resolves.toEqual({ commands: [] });

    trustRow.trustUntil = new Date(NOW - 1_000);
    await expect(
      checkin(backend, { deviceId: "device-1", ...identity.proof, mdmOrigin }),
    ).rejects.toMatchObject({ _tag: "UnknownDevice" });
  });

  it("does not disclose commands to a device presenting another device's serial", async () => {
    const now = new Date("2024-03-01T00:00:00Z");
    const { backend, db, ca } = await setup({
      requireDeviceIdentity: true,
      devices: [
        {
          id: "target",
          organizationId: "org-early",
          proto: "win",
          status: "enrolled",
          name: "TARGET",
          dmIdentifier: "device-1",
          enrolledAt: now,
          lastSeenAt: now,
        },
        {
          id: "other",
          organizationId: "org-early",
          proto: "win",
          status: "enrolled",
          name: "OTHER",
          dmIdentifier: "device-2",
          enrolledAt: now,
          lastSeenAt: now,
        },
      ],
    });
    const targetIdentity = await signTestIdentity(ca, "device-1");
    const targetRowIdentity = await signTestIdentity(ca, "device-1");
    db.store[tableName(schema.scepIssuedCertificate)] = [
      issuedCertificateRow(targetRowIdentity.serial, "target"),
      issuedCertificateRow(targetIdentity.serial, "other"),
    ];
    const commandTable = tableName(schema.deviceCommand);
    (db.store[commandTable] ??= []).push({
      __table: commandTable,
      id: "target-command",
      organizationId: "org-early",
      deviceId: "target",
      requestType: "WindowsSyncML",
      payload: { kind: "Get", locURI: "./Vendor/MSFT/Dummy/Read", format: "chr" },
      status: "queued",
      dedupeKey: null,
      expiresAt: null,
      resultStatus: null,
      resultDetail: null,
      createdAt: now,
      updatedAt: now,
    });

    await expect(
      checkin(backend, {
        deviceId: "device-1",
        ...targetIdentity.proof,
        mdmOrigin,
      }),
    ).rejects.toMatchObject({ _tag: "UnknownDevice" as const });
    expect(dbRows(db, commandTable)).toMatchObject([{ id: "target-command", status: "queued" }]);
    expect(dbRows(db, tableName(schema.auditLog)).some((row) => row.action === "mdm.checkin")).toBe(
      false,
    );
  });

  it("enforces identity on management events but allows enrollment with a tenant token", async () => {
    const { backend, db, ca } = await setup({
      requireDeviceIdentity: true,
      windowsOrganizationId: null,
    });

    const token = await createWindowsTenantToken("org-early", authSecret);

    // Enrollment events arrive before a client certificate exists.
    await expect(
      run(
        backend.windowsDeviceEvent(
          { deviceId: "device-2", tenantToken: token, mdmOrigin },
          { _tag: "Enrolled" as const, deviceId: "device-2" },
        ),
      ),
    ).resolves.toBeUndefined();

    const enrolledDevice = dbRows(db, tableName(schema.device))[0];
    const identity = await signTestIdentity(ca, "device-2");
    db.store[tableName(schema.scepIssuedCertificate)] = [
      issuedCertificateRow(identity.serial, enrolledDevice.id as string),
    ];

    await expect(
      run(
        backend.windowsDeviceEvent(
          { deviceId: "device-2", tenantToken: token, mdmOrigin },
          { _tag: "ManagementCheckin" as const, deviceId: "device-2" },
        ),
      ),
    ).rejects.toMatchObject({ _tag: "UnknownDevice" as const });

    await expect(
      run(
        backend.windowsDeviceEvent(
          {
            deviceId: "device-2",
            ...identity.proof,
            tenantToken: token,
            mdmOrigin,
          },
          { _tag: "ManagementCheckin" as const, deviceId: "device-2" },
        ),
      ),
    ).resolves.toBeUndefined();
  });
});

describe("Windows federated Entra enrollment", () => {
  const setupFederated = async () => {
    const signer = await makeFederatedSigner();

    const setupResult = await setup({
      ssoConfig: [federatedSsoConfig("org-early")],
      federated: {
        enabled: true,
        audience: federatedAudience,
        jwks: signer.jwks,
      },
    });

    return { ...setupResult, signer };
  };

  it("advertises Federated with a tenant-specific auth service URL", async () => {
    const { backend } = await setupFederated();
    const token = await createWindowsTenantToken("org-early", authSecret);

    const response = await run(
      backend.windowsDiscovery({
        requestVersion: "5.0",
        deviceType: "CIMClient_Windows",
        applicationVersion: "10.0",
        osEdition: 48,
        authPolicies: ["Federated"],
        tenantToken: token,
        mdmOrigin,
      }),
    );

    expect(response.authPolicy).toBe("Federated");
    expect(response.authServiceUrl).toContain(federatedTenantId);
    expect(response.authServiceUrl).toContain("/wsfed");
    expect(response.enrollmentPolicyServiceUrl).toContain("/mdm/windows/policy?tenant=");
  });

  it("keeps OnPremise when the client does not offer Federated", async () => {
    const { backend } = await setupFederated();
    const token = await createWindowsTenantToken("org-early", authSecret);

    const response = await run(
      backend.windowsDiscovery({
        requestVersion: "5.0",
        deviceType: "CIMClient_Windows",
        applicationVersion: "10.0",
        osEdition: 48,
        authPolicies: ["OnPremise"],
        tenantToken: token,
        mdmOrigin,
      }),
    );

    expect(response.authPolicy).toBe("OnPremise");
    expect(response.authServiceUrl).toBeUndefined();
  });

  it("keeps OnPremise policy/enroll working for a federated-configured tenant", async () => {
    const { backend } = await setupFederated();
    const tenantToken = await createWindowsTenantToken("org-early", authSecret);
    const policy = await run(backend.getWindowsEnrollmentPolicy("", { tenantToken }));
    expect(policy.authToken).toBeTruthy();

    const enrolled = await run(
      backend.windowsEnroll({
        ...enrollmentRequest(policy.authToken, await makeCsr("ONPREM-HOST")),
        tenantToken,
      }),
    );

    expect(enrolled.signedCertificate).toContain("BEGIN CERTIFICATE");
  });

  it("fails closed when a federated-mode tenant token is used without a JWT", async () => {
    const { backend } = await setupFederated();

    const federatedToken = await createWindowsTenantToken("org-early", authSecret, {
      federated: true,
    });

    await expect(
      run(backend.getWindowsEnrollmentPolicy("", { tenantToken: federatedToken })),
    ).rejects.toBeInstanceOf(UnknownDevice);
  });

  it("validates the Entra token before issuing a WSTEP policy token", async () => {
    const { backend, signer } = await setupFederated();
    const tenantToken = await createWindowsTenantToken("org-early", authSecret);
    const jwt = await makeFederatedToken(signer);
    const policy = await run(backend.getWindowsEnrollmentPolicy(jwt, { tenantToken }));

    expect(policy.authToken).toBeTruthy();
    expect(policy.authToken.split(".")).toHaveLength(3);
  });

  it("fails closed for a token with an invalid signature", async () => {
    const { backend } = await setupFederated();
    const tenantToken = await createWindowsTenantToken("org-early", authSecret);
    const otherSigner = await makeFederatedSigner();
    const jwt = await makeFederatedToken(otherSigner);

    await expect(
      run(backend.getWindowsEnrollmentPolicy(jwt, { tenantToken })),
    ).rejects.toBeInstanceOf(UnknownDevice);
  });

  it("fails closed when the token tenant does not match the enrollment tenant", async () => {
    const { backend, signer } = await setupFederated();
    const tenantToken = await createWindowsTenantToken("org-early", authSecret);

    const jwt = await makeFederatedToken(signer, {
      tid: "33333333-3333-3333-3333-333333333333",
      iss: "https://login.microsoftonline.com/33333333-3333-3333-3333-333333333333/v2.0",
    });

    await expect(
      run(backend.getWindowsEnrollmentPolicy(jwt, { tenantToken })),
    ).rejects.toBeInstanceOf(UnknownDevice);
  });

  it("enrolls a device with a valid federated token", async () => {
    const { backend, signer, db } = await setupFederated();
    const tenantToken = await createWindowsTenantToken("org-early", authSecret);
    const jwt = await makeFederatedToken(signer);

    const result = await run(
      backend.windowsEnroll({
        ...enrollmentRequest(jwt, await makeCsr("FEDERATED-HOST")),
        tenantToken,
      }),
    );

    expect(result.deviceId).toBe("device-1");
    expect(result.signedCertificate).toContain("BEGIN CERTIFICATE");
    const devices = dbRows(db, tableName(schema.device));
    expect(devices.some((device) => device.dmIdentifier === "device-1")).toBe(true);
  });

  it("refreshes JWKS once for an unknown kid and then reuses the rotated key", async () => {
    const current = await makeFederatedSigner();
    const rotated = withKeyId(await makeFederatedSigner(), "rotated-key");
    let fetches = 0;
    const { backend } = await setup({
      ssoConfig: [federatedSsoConfig("org-early")],
      federated: {
        enabled: true,
        audience: federatedAudience,
        jwksUri: () => "https://example.test/keys",
        fetch: async () => {
          fetches++;

          return new Response(JSON.stringify(fetches === 1 ? current.jwks : rotated.jwks), {
            status: 200,
            headers: { "content-type": "application/json" },
          });
        },
      },
    });
    const tenantToken = await createWindowsTenantToken("org-early", authSecret);

    await run(
      backend.getWindowsEnrollmentPolicy(await makeFederatedToken(current), { tenantToken }),
    );
    expect(fetches).toBe(1);

    const rotatedToken = await makeFederatedToken(rotated, {}, "rotated-key");

    await expect(
      run(backend.getWindowsEnrollmentPolicy(rotatedToken, { tenantToken })),
    ).resolves.toMatchObject({ authToken: expect.stringMatching(WINDOWS_AUTH_TOKEN) });
    expect(fetches).toBe(2);
    await run(backend.getWindowsEnrollmentPolicy(rotatedToken, { tenantToken }));
    expect(fetches).toBe(2);
  });

  it("coalesces concurrent unknown-kid refreshes", async () => {
    const current = await makeFederatedSigner();
    const rotated = withKeyId(await makeFederatedSigner(), "rotated-key");
    let fetches = 0;
    let enteredFirst!: () => void;
    const firstEntered = new Promise<void>((resolve) => {
      enteredFirst = resolve;
    });
    let releaseFirst!: () => void;
    const firstFetch = new Promise<void>((resolve) => {
      releaseFirst = resolve;
    });
    const { backend } = await setup({
      ssoConfig: [federatedSsoConfig("org-early")],
      federated: {
        enabled: true,
        audience: federatedAudience,
        jwksUri: () => "https://example.test/keys",
        fetch: async () => {
          const count = ++fetches;

          if (count === 1) {
            enteredFirst();
            await firstFetch;
          }

          return new Response(JSON.stringify(count === 1 ? current.jwks : rotated.jwks), {
            status: 200,
          });
        },
      },
    });
    const tenantToken = await createWindowsTenantToken("org-early", authSecret);
    const rotatedToken = await makeFederatedToken(rotated, {}, "rotated-key");

    const both = Promise.all([
      run(backend.getWindowsEnrollmentPolicy(rotatedToken, { tenantToken })),
      run(backend.getWindowsEnrollmentPolicy(rotatedToken, { tenantToken })),
    ]);

    // Hold the first JWKS fetch open until both requests are in flight, so the
    // coalescing window is created by the test rather than by a fixed sleep.
    await firstEntered;
    releaseFirst();
    await both;

    expect(fetches).toBe(2);
  });

  it("respects the refresh cooldown for repeated unknown kids", async () => {
    const current = await makeFederatedSigner();
    const signer = await makeFederatedSigner();
    let fetches = 0;
    const { backend } = await setup({
      ssoConfig: [federatedSsoConfig("org-early")],
      federated: {
        enabled: true,
        audience: federatedAudience,
        jwksUri: () => "https://example.test/keys",
        fetch: async () => {
          fetches++;

          return new Response(JSON.stringify(current.jwks), { status: 200 });
        },
      },
    });
    const tenantToken = await createWindowsTenantToken("org-early", authSecret);
    const unknown = await makeFederatedToken(signer, {}, "unknown-key");

    await expect(
      run(backend.getWindowsEnrollmentPolicy(unknown, { tenantToken })),
    ).rejects.toBeInstanceOf(UnknownDevice);
    expect(fetches).toBe(2);
    await expect(
      run(backend.getWindowsEnrollmentPolicy(unknown, { tenantToken })),
    ).rejects.toMatchObject({ _tag: "InternalServerError" });
    expect(fetches).toBe(2);
  });

  it("exposes JWKS outages as typed federation failures", async () => {
    const signer = await makeFederatedSigner();
    const verifier = makeFederatedTokenVerifier();
    const result = await run(
      verifier
        .validate({
          token: await makeFederatedToken(signer),
          tenantId: federatedTenantId,
          audience: federatedAudience,
          jwksUri: "https://example.test/keys",
          fetch: async () => new Response("unavailable", { status: 503 }),
        })
        .pipe(Effect.result),
    );

    expect(result).toMatchObject({
      _tag: "Failure",
      failure: { _tag: "FederatedTokenError", reason: "jwks" },
    });
  });
});

describe("SCEP CSR signing helper", () => {
  it("signs a PKCS#10 CSR with the CA and client-auth extensions", async () => {
    const ca = await makeCa();

    const signed = await run(
      signScepCsr({
        csr: await makeCsr("WINDOWS-HOST"),
        caCertPem: ca.certPem,
        caPrivateKeyJwk: ca.privateKeyJwk,
        deviceId: "device-extension",
      }),
    );

    const certificate = signed.certificate;
    expect(await certificate.verify(ca.certificate)).toBe(true);
    const extensionIds = certificate.extensions?.map((extension) => extension.extnID) ?? [];
    expect(extensionIds.filter((id) => id === "2.5.29.37")).toHaveLength(1);
    expect(extensionIds).toContain("1.3.6.1.4.1.311.66.1.0");

    const eku = certificate.extensions!.find((extension) => extension.extnID === "2.5.29.37")!;
    expect(new Uint8Array(eku.extnValue.valueBlock.valueHexView)).toEqual(
      new Uint8Array(
        new asn1js.Sequence({
          value: [new asn1js.ObjectIdentifier({ value: "1.3.6.1.5.5.7.3.2" })],
        }).toBER(false),
      ),
    );
  });
});

describe("Windows command history and desired-state policy", () => {
  const table = (value: any) => tableName(value);

  const checkin = (
    backend: Awaited<ReturnType<typeof setup>>["backend"],
    input: {
      statuses?: WindowsManagementRequest["statuses"];
      alerts?: WindowsManagementRequest["alerts"];
      results?: WindowsManagementRequest["results"];
    } = {},
  ) =>
    run(
      backend.windowsManagementCheckin(
        { deviceId: "device-1", mdmOrigin },
        {
          sessionID: "1",
          msgID: "1",
          source: "device-1",
          target: origin,
          statuses: input.statuses ?? [],
          alerts: input.alerts ?? [],
          results: input.results,
        },
      ),
    );

  const seedPolicy = (
    db: ReturnType<typeof makeDb>,
    deviceId: string,
    nodes: ReadonlyArray<{ omaUri: string; value: Schema.Json; format?: string }>,
  ) => {
    const createdAt = new Date("2024-01-01T00:00:00Z");

    db.store[table(schema.policy)] = [
      {
        id: "policy-1",
        organizationId: "org-early",
        name: "Windows security",
        notes: null,
        priority: 0,
        enabled: true,
        createdAt,
        updatedAt: createdAt,
        __table: table(schema.policy),
      },
    ];
    db.store[table(schema.devicePolicy)] = [
      {
        deviceId,
        policyId: "policy-1",
        mode: "include",
        __table: table(schema.devicePolicy),
      },
    ];
    db.store[table(schema.configuration)] = [
      {
        kind: "mttx.windows.custom.security",
        policyId: "policy-1",
        data: { nodes },
        hash: "hash-1",
        __table: table(schema.configuration),
      },
    ];
  };

  const seedPfxPolicy = async (db: ReturnType<typeof makeDb>, deviceId: string) => {
    const createdAt = new Date("2024-01-01T00:00:00Z");
    const pfx = new Uint8Array([0x30, 0x82, 0x01, 0x02]);

    seedPolicy(db, deviceId, []);
    db.store[table(schema.configuration)][0].kind = "mttx.windows.pfx.wifi";
    db.store[table(schema.configuration)][0].data = {
      channel: "device",
      keyLocation: "software",
      certificatePem: "-----BEGIN CERTIFICATE-----\nMIIB\n-----END CERTIFICATE-----",
      subject: "person@example.com",
      notAfter: "2027-01-01T00:00:00.000Z",
      fingerprintSha256: "a".repeat(64),
      materialSha256: "b".repeat(64),
    };
    db.store[table(schema.policyCertificateMaterial)] = [
      {
        __table: table(schema.policyCertificateMaterial),
        kind: "mttx.windows.pfx.wifi",
        policyId: "policy-1",
        organizationId: "org-early",
        sealedPfx: await sealSecret(authSecret, arrayBufferToBase64(pfx.buffer)),
        sealedPassword: await sealSecret(authSecret, "pfx-secret"),
        fileName: "person.pfx",
        certificatePem: "-----BEGIN CERTIFICATE-----\nMIIB\n-----END CERTIFICATE-----",
        subject: "person@example.com",
        notAfter: new Date("2027-01-01T00:00:00.000Z"),
        fingerprintSha256: "a".repeat(64),
        materialSha256: "b".repeat(64),
        createdAt,
        updatedAt: createdAt,
      },
    ];

    return pfx;
  };

  const enroll = async () => {
    const result = await setup();

    const policy = await run(result.backend.getWindowsEnrollmentPolicy(""));

    await run(result.backend.windowsEnroll(enrollmentRequest(policy.authToken, await makeCsr())));

    const device = dbRows(result.db, table(schema.device))[0];

    return { ...result, device };
  };

  it("creates a row for each policy Replace and reconciles its result", async () => {
    const { backend, db, device } = await enroll();

    suppressInventory(db);
    seedPolicy(db, String(device.id), [
      {
        omaUri: "./Vendor/MSFT/Policy/Config/DeviceLock/EnforceLockScreenAndLogonImage",
        value: 1,
        format: "int",
      },
    ]);

    const first = await checkin(backend);
    const replace = first.commands.find((command) => command.kind === "Replace")!;

    expect(replace.locURI).toBe(
      "./Vendor/MSFT/Policy/Config/DeviceLock/EnforceLockScreenAndLogonImage",
    );
    expect(replace.cmdID.startsWith("winp-r-")).toBe(true);

    const delivered = dbRows(db, table(schema.deviceCommand)).find(
      (row) => row.id === replace.cmdID,
    );

    expect(delivered).toMatchObject({
      requestType: WINDOWS_POLICY_REPLACE_REQUEST_TYPE,
      status: "sent",
    });
    expect(commandPayload(delivered!)?.locURI).toBe(replace.locURI);

    const second = await checkin(backend, {
      statuses: [{ cmdID: "1", cmdRef: replace.cmdID, data: "200" }],
    });

    expect(second.commands).toEqual([]);
    expect(dbRows(db, table(schema.device))[0].windowsPolicyApplied).toContain(replace.locURI);
    expect(
      dbRows(db, table(schema.deviceCommand)).find((row) => row.id === replace.cmdID),
    ).toMatchObject({ status: "succeeded", resultStatus: "200" });
  });

  it("delivers the first PFX blob as Add and seals the stored command payload", async () => {
    const { backend, db, device } = await enroll();

    suppressInventory(db);
    const pfx = await seedPfxPolicy(db, String(device.id));
    const pfxBase64 = arrayBufferToBase64(pfx.buffer);
    const first = await checkin(backend);
    const add = first.commands.find(
      (command) => command.kind === "Add" && (command.locURI ?? "").endsWith("/PFXCertBlob"),
    );

    expect(add).toBeDefined();
    expect(add?.data).toBe(pfxBase64);
    expect(first.commands.some((command) => command.locURI?.endsWith("/PFXCertPassword"))).toBe(
      true,
    );

    const stored = dbRows(db, table(schema.deviceCommand)).find((row) => row.id === add?.cmdID);

    expect(stored).toMatchObject({ requestType: WINDOWS_POLICY_REPLACE_REQUEST_TYPE });
    expect(JSON.stringify(stored?.payload)).not.toContain(pfxBase64);
    expect(JSON.stringify(stored?.payload)).not.toContain("pfx-secret");
  });

  it("delivers a queued packaged-app Add command", async () => {
    const { backend, db } = await setup();
    const policy = await run(backend.getWindowsEnrollmentPolicy(""));
    await run(backend.windowsEnroll(enrollmentRequest(policy.authToken, await makeCsr())));
    suppressInventory(db);

    const deviceRow = db.store[tableName(schema.device)][0];
    const commandTable = tableName(schema.deviceCommand);
    const packageFamilyName = "Contoso.App_8wekyb3d8bbwe";
    const locURI =
      "./Device/Vendor/MSFT/EnterpriseModernAppManagement/AppInstallation/" + packageFamilyName;

    (db.store[commandTable] ??= []).push({
      __table: commandTable,
      id: "msix-add-1",
      organizationId: "org-early",
      deviceId: deviceRow.id,
      requestType: "WindowsAddApplication",
      payload: { kind: "Add", locURI, data: "", format: "chr" },
      status: "queued",
      // The command budget is measured against the real clock, so a fixture
      // date a month old would be expired instead of delivered.
      createdAt: new Date(),
      updatedAt: new Date(),
    });

    const first = await checkin(backend);
    const add = first.commands.find((command) => command.cmdID === "msix-add-1");

    expect(add).toMatchObject({ kind: "Add", locURI });

    await checkin(backend, {
      statuses: [{ cmdID: "1", cmdRef: "msix-add-1", data: "200" }],
    });

    expect(dbRows(db, commandTable).find((row) => row.id === "msix-add-1")).toMatchObject({
      status: "succeeded",
      resultStatus: "200",
    });
  });

  it("confirms a packaged-app uninstall from the command result", async () => {
    const { backend, db } = await setup();
    const policy = await run(backend.getWindowsEnrollmentPolicy(""));
    await run(backend.windowsEnroll(enrollmentRequest(policy.authToken, await makeCsr())));
    suppressInventory(db);

    const deviceRow = db.store[tableName(schema.device)][0];
    const commandTable = tableName(schema.deviceCommand);
    const uninstallTable = tableName(schema.applicationUninstall);
    const installTable = tableName(schema.applicationInstall);

    (db.store[installTable] ??= []).push({
      __table: installTable,
      id: "install-1",
      organizationId: "org-early",
      deviceId: deviceRow.id,
      applicationId: "app-1",
      installerId: null,
      platform: "win",
      bundleId: "Contoso.App_8wekyb3d8bbwe",
      createdAt: new Date(NOW),
      updatedAt: new Date(NOW),
    });

    (db.store[commandTable] ??= []).push({
      __table: commandTable,
      id: "msix-remove-1",
      organizationId: "org-early",
      deviceId: deviceRow.id,
      requestType: "WindowsRemoveApplication",
      payload: {
        kind: "Delete",
        locURI:
          "./Device/Vendor/MSFT/EnterpriseModernAppManagement/AppManagement/nonStore/Contoso.App_8wekyb3d8bbwe",
      },
      status: "sent",
      createdAt: new Date(NOW),
      updatedAt: new Date(NOW),
    });

    (db.store[uninstallTable] ??= []).push({
      __table: uninstallTable,
      id: "uninstall-1",
      organizationId: "org-early",
      deviceId: deviceRow.id,
      applicationId: "app-1",
      platform: "win",
      bundleId: "Contoso.App_8wekyb3d8bbwe",
      commandId: "msix-remove-1",
      status: "queued",
      verification: "command",
      requestedAt: new Date(NOW),
      deadline: new Date(NOW + 24 * 60 * 60 * 1000),
      createdAt: new Date(NOW),
      updatedAt: new Date(NOW),
    });

    await checkin(backend, {
      statuses: [{ cmdID: "1", cmdRef: "msix-remove-1", data: "200" }],
    });

    expect(dbRows(db, uninstallTable).find((row) => row.id === "uninstall-1")).toMatchObject({
      status: "succeeded",
      resultDetail: expect.stringContaining("accepted the removal request"),
    });
    expect(dbRows(db, installTable)).toEqual([]);
  });

  it("uses Add again after a parent Delete clears the applied blob", async () => {
    const { backend, db, device } = await enroll();

    suppressInventory(db);
    await seedPfxPolicy(db, String(device.id));
    const first = await checkin(backend);
    const add = first.commands.find(
      (command) => command.kind === "Add" && (command.locURI ?? "").endsWith("/PFXCertBlob"),
    )!;

    await checkin(backend, { statuses: [{ cmdID: "1", cmdRef: add.cmdID, data: "200" }] });
    expect(dbRows(db, table(schema.device))[0].windowsPolicyApplied).toContain(add.locURI);

    db.store[table(schema.policy)][0].enabled = false;
    const removed = await checkin(backend);
    const parentDelete = removed.commands.find(
      (command) =>
        command.kind === "Delete" &&
        (command.locURI ?? "").endsWith("/PFXCertInstall/policy-1-mttx-windows-pfx-wifi"),
    );

    expect(parentDelete).toBeDefined();
    await checkin(backend, {
      statuses: [{ cmdID: "1", cmdRef: parentDelete!.cmdID, data: "200" }],
    });

    db.store[table(schema.policy)][0].enabled = true;
    const readded = await checkin(backend);
    const blobCommands = readded.commands.filter((command) =>
      (command.locURI ?? "").endsWith("/PFXCertBlob"),
    );

    expect(blobCommands.map((command) => command.kind)).toEqual(["Add"]);
  });

  it("records the rejected OMA-URI and status on the device", async () => {
    const { backend, db, device } = await enroll();

    suppressInventory(db);
    seedPolicy(db, String(device.id), [
      { omaUri: "./Vendor/MSFT/Policy/Config/Defender/AllowRealtimeMonitoring", value: 1 },
    ]);

    const first = await checkin(backend);
    const replace = first.commands.find((command) => command.kind === "Replace")!;

    await checkin(backend, {
      statuses: [{ cmdID: "1", cmdRef: replace.cmdID, data: "400" }],
    });

    expect(
      dbRows(db, table(schema.deviceCommand)).find((row) => row.id === replace.cmdID),
    ).toMatchObject({
      status: "failed",
      resultStatus: "400",
    });
    expect(dbRows(db, table(schema.device))[0].windowsPolicyFailures).toEqual([
      expect.objectContaining({
        uri: replace.locURI,
        resultStatus: "400",
        detail: expect.stringContaining(replace.locURI!),
      }),
    ]);

    // The rejection stays visible instead of being overwritten immediately.
    expect((await checkin(backend)).commands).toEqual([]);
  });

  it.each(["source", "target"] as const)(
    "records a policy alert that names the OMA-URI in %s",
    async (location) => {
      const { backend, db, device } = await enroll();

      suppressInventory(db);
      seedPolicy(db, String(device.id), [
        { omaUri: "./Vendor/MSFT/Policy/Config/Defender/AllowRealtimeMonitoring", value: 1 },
      ]);

      const first = await checkin(backend);
      const replace = first.commands.find((command) => command.kind === "Replace")!;
      const items =
        location === "source"
          ? [{ source: { locURI: replace.locURI! } }]
          : [{ target: { locURI: replace.locURI! } }];

      await checkin(backend, {
        alerts: [{ cmdID: "9", data: "500", items }],
      });

      expect(
        dbRows(db, table(schema.deviceCommand)).find((row) => row.id === replace.cmdID),
      ).toMatchObject({ status: "failed", resultStatus: "500" });
      expect(dbRows(db, table(schema.device))[0].windowsPolicyFailures).toEqual([
        expect.objectContaining({ uri: replace.locURI, resultStatus: "500" }),
      ]);
    },
  );

  it("emits Delete when a policy stops providing an applied setting", async () => {
    const { backend, db, device } = await enroll();

    suppressInventory(db);
    seedPolicy(db, String(device.id), [
      { omaUri: "./Vendor/MSFT/Policy/Config/Defender/AllowRealtimeMonitoring", value: 1 },
    ]);

    const first = await checkin(backend);
    const replace = first.commands.find((command) => command.kind === "Replace")!;

    await checkin(backend, { statuses: [{ cmdID: "1", cmdRef: replace.cmdID, data: "200" }] });

    // Disabling the policy removes its configuration from the device's
    // effective set.
    db.store[table(schema.devicePolicy)] = [];

    const removed = await checkin(backend);
    const remove = removed.commands.find((command) => command.kind === "Delete")!;

    expect(remove.locURI).toBe(replace.locURI);
    expect(remove.cmdID.startsWith("winp-d-")).toBe(true);
    expect(
      dbRows(db, table(schema.deviceCommand)).find((row) => row.id === remove.cmdID),
    ).toMatchObject({ requestType: WINDOWS_POLICY_DELETE_REQUEST_TYPE, status: "sent" });
    expect(dbRows(db, table(schema.device))[0].windowsPolicyReverting).toEqual([replace.locURI]);

    await checkin(backend, { statuses: [{ cmdID: "1", cmdRef: remove.cmdID, data: "200" }] });

    const reverted = dbRows(db, table(schema.device))[0];

    expect(reverted.windowsPolicyApplied).toEqual([]);
    expect(reverted.windowsPolicyDelivered).toEqual([]);
    expect(reverted.windowsPolicyReverting).toEqual([]);
    expect(dateValue(reverted.windowsPolicyRevertedAt)).toBeInstanceOf(Date);
  });

  it("deletes every setting when the policy is disabled, and repeats safely", async () => {
    const { backend, db, device } = await enroll();

    suppressInventory(db);
    seedPolicy(db, String(device.id), [
      {
        omaUri: "./Vendor/MSFT/Policy/Config/Defender/AllowRealtimeMonitoring",
        value: 1,
      },
      {
        omaUri: "./Vendor/MSFT/Policy/Config/DeviceLock/EnforceLockScreenAndLogonImage",
        value: 1,
        format: "int",
      },
    ]);

    const first = await checkin(backend);
    const replaces = first.commands.filter((command) => command.kind === "Replace");

    expect(replaces).toHaveLength(2);
    await checkin(backend, {
      statuses: replaces.map((command) => ({ cmdID: "1", cmdRef: command.cmdID, data: "200" })),
    });

    // Disabling keeps the assignment and configuration but removes the
    // policy from resolution, so every delivered OMA-URI must be deleted.
    db.store[table(schema.policy)][0].enabled = false;

    const removed = await checkin(backend);
    const deletes = removed.commands.filter((command) => command.kind === "Delete");

    expect(deletes.map((command) => command.locURI).sort()).toEqual(
      replaces.map((command) => command.locURI).sort(),
    );
    expect(deletes.every((command) => command.cmdID.startsWith("winp-d-"))).toBe(true);
    expect(dbRows(db, table(schema.device))[0].windowsPolicyReverting).toHaveLength(2);

    // Until the device acknowledges a delete, a check-in re-issues the same
    // command rather than creating a second delete row for the URI.
    const before = dbRows(db, table(schema.deviceCommand)).length;
    const repeated = await checkin(backend);
    const repeatedDeletes = repeated.commands.filter((command) => command.kind === "Delete");

    expect(repeatedDeletes.map((command) => command.cmdID).sort()).toEqual(
      deletes.map((command) => command.cmdID).sort(),
    );
    expect(dbRows(db, table(schema.deviceCommand))).toHaveLength(before);

    await checkin(backend, {
      statuses: repeatedDeletes.map((command) => ({
        cmdID: "1",
        cmdRef: command.cmdID,
        data: "200",
      })),
    });

    const reverted = dbRows(db, table(schema.device))[0];

    expect(reverted.windowsPolicyApplied).toEqual([]);
    expect(reverted.windowsPolicyDelivered).toEqual([]);
    expect(reverted.windowsPolicyReverting).toEqual([]);

    // A later check-in has nothing left to delete.
    expect((await checkin(backend)).commands).toEqual([]);
  });

  it("creates a row for each inventory Get and marks answered nodes", async () => {
    const { backend, db } = await enroll();

    const first = await checkin(backend);
    const gets = first.commands.filter((command) => command.kind === "Get");

    expect(gets.length).toBe(
      WINDOWS_INVENTORY_REQUESTS.length + WINDOWS_APPLICATION_INVENTORY_REQUESTS.length,
    );

    const rows = dbRows(db, table(schema.deviceCommand));

    for (const request of WINDOWS_INVENTORY_REQUESTS) {
      const row = rows.find(
        (candidate) =>
          commandPayload(candidate)?.cmdID === request.cmdID &&
          candidate.requestType === "WindowsInventoryGet",
      );

      expect(row, `missing command row for ${request.cmdID}`).toBeDefined();
      expect(row!.status).toBe("sent");
    }

    await checkin(backend, {
      results: [
        {
          cmdID: "3",
          cmdRef: "windows-inventory-serial",
          items: [{ source: { locURI: WINDOWS_INVENTORY_URI.serial }, data: "SERIAL-999" }],
        },
      ],
    });

    expect(
      dbRows(db, table(schema.deviceCommand)).find(
        (row) => commandPayload(row)?.cmdID === "windows-inventory-serial",
      ),
    ).toMatchObject({ status: "succeeded", resultStatus: "200" });
    expect(dbRows(db, table(schema.device))[0].serial).toBe("SERIAL-999");
  });

  it("delivers a queued unenroll Exec and completes when the device acknowledges it", async () => {
    const { backend, db, device } = await enroll();

    suppressInventory(db);

    const createdAt = new Date(NOW);

    db.store[table(schema.deviceCommand)] = [
      {
        id: "unenroll-1",
        organizationId: "org-early",
        deviceId: device.id,
        requestType: WINDOWS_UNENROLL_REQUEST_TYPE,
        payload: {
          kind: "Exec",
          locURI: windowsUnenrollUri(WINDOWS_MDM_PROVIDER_ID),
          data: WINDOWS_MDM_PROVIDER_ID,
          format: "chr",
        },
        status: "queued",
        dedupeKey: null,
        expiresAt: null,
        resultStatus: null,
        resultDetail: null,
        createdAt,
        updatedAt: createdAt,
        __table: table(schema.deviceCommand),
      },
    ];

    const delivered = await checkin(backend);
    const command = delivered.commands.find((entry) => entry.kind === "Exec")!;

    expect(command.locURI).toBe(windowsUnenrollUri(WINDOWS_MDM_PROVIDER_ID));
    expect(command.data).toBe(WINDOWS_MDM_PROVIDER_ID);

    await checkin(backend, { statuses: [{ cmdID: "1", cmdRef: "unenroll-1", data: "200" }] });

    expect(dbRows(db, table(schema.device))[0].status).toBe("unenrolled");
    expect(
      dbRows(db, table(schema.deviceCommand)).find((row) => row.id === "unenroll-1"),
    ).toMatchObject({ status: "succeeded" });
  });

  it("handles a device-initiated unenroll Generic Alert", async () => {
    const { backend, db, device } = await enroll();

    suppressInventory(db);

    const [certificate] = dbRows(db, table(schema.scepIssuedCertificate));

    expect(certificate).toBeDefined();

    await checkin(backend, { alerts: [{ cmdID: "9", data: "1226" }] });

    expect(dbRows(db, table(schema.device))[0].status).toBe("unenrolled");
    expect(
      dbRows(db, table(schema.scepIssuedCertificate)).find((row) => row.deviceId === device.id)
        ?.revokedAt,
    ).toBeInstanceOf(Date);
  });
});

describe("Windows partial application inventory", () => {
  it("keeps Win32 rows when only the MSI block arrives", async () => {
    const { backend, db } = await setup();
    const policy = await run(backend.getWindowsEnrollmentPolicy(""));
    await run(backend.windowsEnroll(enrollmentRequest(policy.authToken, await makeCsr())));

    const device = dbRows(db, tableName(schema.device))[0];
    const reportedAt = new Date("2024-01-01T00:00:00Z");

    const application = (bundleId: string, isManaged: boolean) => ({
      deviceId: device.id,
      organizationId: device.organizationId,
      bundleId,
      name: bundleId,
      version: null,
      shortVersion: null,
      publisher: null,
      bundleSize: null,
      dynamicSize: null,
      hasUpdateAvailable: false,
      isManaged,
      lastReportedAt: reportedAt,
      __table: tableName(schema.deviceApplication),
    });

    db.store[tableName(schema.deviceApplication)] = [
      application("WIN32-APP", false),
      application("STALE-MANAGED", true),
    ];

    const msi = (field: string, value: string) => ({
      source: {
        locURI: `./Device/Vendor/MSFT/EnterpriseDesktopAppManagement/MSI/MANAGED-APP/${field}`,
      },
      data: value,
    });

    await run(
      backend.windowsManagementCheckin(
        { deviceId: "device-1", mdmOrigin },
        {
          sessionID: "1",
          msgID: "1",
          source: "device-1",
          target: origin,
          statuses: [],
          alerts: [],
          results: [
            {
              cmdID: "3",
              cmdRef: "windows-app-inventory-msi",
              items: [msi("Name", "Managed Client"), msi("Version", "2.0.0"), msi("Status", "70")],
            },
          ],
        },
      ),
    );

    const rows = dbRows(db, tableName(schema.deviceApplication));

    expect(rows.map((row) => row.bundleId).sort()).toEqual(["MANAGED-APP", "WIN32-APP"]);
    expect(rows.find((row) => row.bundleId === "MANAGED-APP")).toMatchObject({
      isManaged: true,
    });
    expect(rows.find((row) => row.bundleId === "WIN32-APP")).toMatchObject({
      isManaged: false,
    });
  });

  it("records a failed application Get so the report is classified as partial", async () => {
    const { backend, db } = await setup();
    const policy = await run(backend.getWindowsEnrollmentPolicy(""));
    await run(backend.windowsEnroll(enrollmentRequest(policy.authToken, await makeCsr())));

    const checkin = (
      input: {
        statuses?: WindowsManagementRequest["statuses"];
        results?: WindowsManagementRequest["results"];
      } = {},
    ) =>
      run(
        backend.windowsManagementCheckin(
          { deviceId: "device-1", mdmOrigin },
          {
            sessionID: "1",
            msgID: "1",
            source: "device-1",
            target: origin,
            statuses: input.statuses ?? [],
            alerts: [],
            results: input.results,
          },
        ),
      );

    await checkin();

    await checkin({
      statuses: [{ cmdID: "1", cmdRef: "windows-app-inventory-win32", data: "404" }],
    });

    const row = dbRows(db, tableName(schema.deviceCommand)).find(
      (candidate) => commandPayload(candidate)?.cmdID === "windows-app-inventory-win32",
    );

    expect(row).toMatchObject({ status: "failed", resultStatus: "404" });
  });
});

describe("Windows failure history", () => {
  const failures = (db: ReturnType<typeof makeDb>) => dbRows(db, tableName(schema.windowsFailure));

  it("records a rejected enrollment when Windows is disabled for the tenant", async () => {
    const { backend, db } = await setup();

    const enrollment = db.store[tableName(schema.enterpriseEnrollment)].find(
      (row) => row.organizationId === "org-early",
    )!;

    enrollment.enabledWindows = false;

    // Policy still issues a WSTEP token; the enrollment step is what refuses.
    const policy = await run(backend.getWindowsEnrollmentPolicy(""));
    await expect(
      run(backend.windowsEnroll(enrollmentRequest(policy.authToken, await makeCsr()))),
    ).rejects.toMatchObject({ _tag: "UnknownDevice" as const });

    expect(failures(db)).toEqual([
      expect.objectContaining({
        organizationId: "org-early",
        phase: "enrollment",
        code: "windows_disabled",
        deviceIdentifier: "device-1",
        hostname: "DESKTOP-TEST",
        deviceId: null,
      }),
    ]);
  });

  it("records a WSTEP failure when the certificate request cannot be signed", async () => {
    const { backend, db } = await setup();

    const policy = await run(backend.getWindowsEnrollmentPolicy(""));
    await expect(
      run(backend.windowsEnroll(enrollmentRequest(policy.authToken, "not-a-csr"))),
    ).rejects.toMatchObject({ _tag: "InternalServerError" as const });

    expect(failures(db)).toEqual([
      expect.objectContaining({
        organizationId: "org-early",
        phase: "wstep",
        code: "certificate_signing_failed",
        deviceIdentifier: "device-1",
      }),
    ]);
    // No partial device row: certificate issuance failed before registration.
    expect(dbRows(db, tableName(schema.device))).toHaveLength(0);
  });

  it("records a management failure for a device that is not enrolled", async () => {
    const { backend, db } = await setup();

    await expect(
      run(
        backend.windowsManagementCheckin(
          { deviceId: "device-unknown", mdmOrigin },
          {
            sessionID: "1",
            msgID: "1",
            source: "device-unknown",
            target: origin,
            statuses: [],
            alerts: [],
          },
        ),
      ),
    ).rejects.toMatchObject({ _tag: "UnknownDevice" as const });

    expect(failures(db)).toEqual([
      expect.objectContaining({
        organizationId: "org-early",
        phase: "command",
        code: "unknown_device",
        deviceIdentifier: "device-unknown",
      }),
    ]);
  });

  it("records a device event failure that the check-in did not cover", async () => {
    const { backend, db } = await setup();

    await expect(
      run(
        backend.windowsDeviceEvent(
          { deviceId: "missing-device", mdmOrigin },
          { _tag: "CommandResult" as const, deviceId: "missing-device", status: "200" },
        ),
      ),
    ).rejects.toMatchObject({ _tag: "UnknownDevice" as const });

    expect(failures(db)).toEqual([
      expect.objectContaining({
        organizationId: "org-early",
        phase: "command",
        code: "unknown_device",
        deviceIdentifier: "missing-device",
      }),
    ]);
  });

  it("coalesces identical faults recorded within the window", async () => {
    const { db } = await setup();

    const input = {
      organizationId: "org-early",
      phase: "enrollment" as const,
      code: "windows_disabled",
      message: "Windows enrollment is disabled for this tenant.",
      deviceIdentifier: "device-1",
    };

    // SAFETY: the fake store implements the select/insert chains the recorder uses.
    const enterpriseDb = db as any;

    await run(recordWindowsFailure(enterpriseDb, input));
    await run(recordWindowsFailure(enterpriseDb, input));

    expect(failures(db)).toHaveLength(1);

    // A different code (or device) is a different fault and is kept.
    await run(
      recordWindowsFailure(enterpriseDb, {
        ...input,
        code: "device_limit_reached",
      }),
    );
    expect(
      failures(db)
        .map((row) => row.code)
        .sort(),
    ).toEqual(["device_limit_reached", "windows_disabled"]);

    // A fault outside the coalescing window appends a new row.
    await run(
      recordWindowsFailure(enterpriseDb, input, {
        now: new Date(FUTURE.getTime() + 5 * 60 * 1_000),
      }),
    );
    expect(failures(db)).toHaveLength(3);
  });

  it("does not attribute a failure when no tenant can be resolved", async () => {
    const { backend, db } = await setup({ windowsOrganizationId: null });

    await expect(
      run(
        backend.windowsDiscovery({
          requestVersion: "5.0",
          deviceType: "CIMClient_Windows",
          applicationVersion: "10.0",
          osEdition: 48,
          authPolicies: ["OnPremise"],
          mdmOrigin,
        }),
      ),
    ).rejects.toMatchObject({ _tag: "UnknownDevice" as const });

    expect(failures(db)).toHaveLength(0);
  });

  it("attributes a protocol fault through the signed tenant token", async () => {
    const { backend, db } = await setup();
    const tenantToken = await createWindowsTenantToken("org-early", authSecret);

    await run(
      backend.windowsRecordFailure!({
        phase: "policy",
        code: "missing_token",
        message: "Missing binary security token",
        tenantToken,
      }),
    );

    expect(failures(db)).toEqual([
      expect.objectContaining({
        organizationId: "org-early",
        phase: "policy",
        code: "missing_token",
        deviceId: null,
      }),
    ]);
  });

  it("attributes a protocol fault through the certificate when the URL token has expired", async () => {
    const { backend, db } = await setup();

    const expiredToken = await createWindowsTenantToken("org-early", authSecret, {
      now: NOW - 8 * 24 * 60 * 60 * 1000,
    });

    await run(
      backend.windowsRecordFailure!({
        phase: "command",
        code: "invalid_syncml",
        message: "Invalid SyncML request",
        tenantToken: expiredToken,
        identityCertificate: "O=Mattrax, OU=org-early, CN=device-1",
      }),
    );

    expect(failures(db)).toEqual([
      expect.objectContaining({
        organizationId: "org-early",
        phase: "command",
        code: "invalid_syncml",
        deviceIdentifier: "device-1",
      }),
    ]);
  });

  it("drops a protocol fault whose tenant token cannot be verified", async () => {
    const { backend, db } = await setup({ windowsOrganizationId: null });

    await run(
      backend.windowsRecordFailure!({
        phase: "enrollment",
        code: "invalid_request",
        message: "Invalid enrollment request",
        tenantToken: "not-a-signed-token",
      }),
    );

    expect(failures(db)).toHaveLength(0);
  });

  it("redacts certificate material and bounds a stored diagnostic", async () => {
    const db = makeDb();

    await run(
      // SAFETY: the fake store implements the insert chain this recorder uses.
      recordWindowsFailure(db as any, {
        organizationId: "org-early",
        phase: "wstep",
        code: "certificate signing failed!",
        message: "m".repeat(900),
        detail:
          "-----BEGIN CERTIFICATE-----\nMIIBc2VjcmV0\n-----END CERTIFICATE----- contact admin@example.com " +
          "A".repeat(80),
      }),
    );

    const [row] = failures(db);

    expect(row.code).toBe("certificate_signing_failed_");
    expect(String(row.message)).toHaveLength(500);
    expect(row.detail).toContain("[certificate]");
    expect(row.detail).toContain("[email]");
    expect(row.detail).toContain("[redacted]");
    expect(row.detail).not.toContain("BEGIN CERTIFICATE");
    expect(row.detail).not.toContain("admin@example.com");
    expect(String(row.detail).length).toBeLessThanOrEqual(1_000);
  });

  it("never throws when the diagnostic insert fails", async () => {
    const db = {
      insert: () => {
        throw new Error("database is down");
      },
    };

    await expect(
      run(
        // SAFETY: only `insert` is reached; it throws before any query typing matters.
        recordWindowsFailure(db as any, {
          organizationId: "org-early",
          phase: "command",
          code: "request_failed",
          message: "Windows request failed.",
        }),
      ),
    ).resolves.toBeUndefined();
  });

  it("prunes records outside the retention window", async () => {
    const now = new Date("2026-01-31T00:00:00Z");
    const old = new Date("2025-12-01T00:00:00Z");

    const db = makeDb({
      [tableName(schema.windowsFailure)]: [
        {
          id: "old",
          organizationId: "org-early",
          phase: "enrollment",
          code: "windows_disabled",
          message: "Old",
          createdAt: old,
        },
        {
          id: "new",
          organizationId: "org-early",
          phase: "command",
          code: "unknown_device",
          message: "New",
          createdAt: now,
        },
      ],
    });

    await expect(
      // SAFETY: the fake store implements the select/delete chains the prune uses.
      run(pruneWindowsFailures(db as any, { now, retentionDays: 30 })),
    ).resolves.toBe(1);
    expect(failures(db).map((row) => row.id)).toEqual(["new"]);
  });
});

describe("Windows MDM activity in the organisation event log", () => {
  const auditRows = (db: ReturnType<typeof makeDb>) => dbRows(db, tableName(schema.auditLog));

  const rowsFor = (db: ReturnType<typeof makeDb>, action: string) =>
    auditRows(db).filter((row) => row.action === action);

  const managementScope = {
    deviceId: "device-1",
    identityCertificate: "CN=device-1,OU=org-early",
    identityCertificateSerial: "0a1b2c",
    clientIp: "203.0.113.9",
    userAgent: "Windows MDM/1.0",
    mdmOrigin,
  };

  const managementRequest = {
    sessionID: "1",
    msgID: "1",
    source: "device-1",
    target: origin,
    statuses: [],
    alerts: [],
  };

  it("records enrollment as a system event with the Windows protocol", async () => {
    const { backend, db } = await setup();
    const policy = await run(backend.getWindowsEnrollmentPolicy(""));

    const result = await run(
      backend.windowsEnroll({
        ...enrollmentRequest(policy.authToken, await makeCsr()),
        clientIp: "203.0.113.9",
        userAgent: "Windows MDM/1.0",
      }),
    );

    const enrolled = rowsFor(db, "device.enrolled");
    expect(enrolled).toHaveLength(1);
    expect(enrolled[0]).toMatchObject({
      organizationId: "org-early",
      actorAccountId: null,
      actorType: "system",
      category: "mdm",
      action: "device.enrolled",
      targetType: "device",
      protocol: "win",
      ip: "203.0.113.9",
      userAgent: "Windows MDM/1.0",
      metadata: { platform: "win", deviceIdentifier: result.deviceId },
    });
  });

  it("coalesces management check-ins per device and keeps the identity", async () => {
    const { backend, db } = await setup();
    const policy = await run(backend.getWindowsEnrollmentPolicy(""));
    await run(backend.windowsEnroll(enrollmentRequest(policy.authToken, await makeCsr())));
    suppressInventory(db);

    await run(backend.windowsManagementCheckin(managementScope, managementRequest));
    await run(backend.windowsManagementCheckin(managementScope, managementRequest));

    const checkIns = rowsFor(db, "mdm.checkin");
    expect(checkIns).toHaveLength(1);
    expect(checkIns[0]).toMatchObject({
      organizationId: "org-early",
      actorAccountId: null,
      actorType: "system",
      category: "mdm",
      action: "mdm.checkin",
      targetType: "device",
      protocol: "win",
      ip: "203.0.113.9",
      userAgent: "Windows MDM/1.0",
      deviceCertificateSerial: "0a1b2c",
      metadata: { checkIns: 2, channels: ["win"] },
    });
  });

  it("records a protocol fault with a bounded reason and the client address", async () => {
    const { backend, db } = await setup();
    const policy = await run(backend.getWindowsEnrollmentPolicy(""));
    await run(backend.windowsEnroll(enrollmentRequest(policy.authToken, await makeCsr())));

    await run(
      backend.windowsRecordFailure!({
        phase: "command",
        code: "invalid_syncml",
        message: "Invalid SyncML request: unexpected element",
        tenantToken: undefined,
        identityCertificate: "CN=device-1,OU=org-early",
        deviceId: "device-1",
        clientIp: "198.51.100.7",
        userAgent: "Windows MDM/1.0",
      }),
    );

    const failures = rowsFor(db, "mdm.failure");
    expect(failures).toHaveLength(1);
    expect(failures[0]).toMatchObject({
      organizationId: "org-early",
      actorAccountId: null,
      actorType: "system",
      action: "mdm.failure",
      protocol: "win",
      ip: "198.51.100.7",
      metadata: { phase: "command", code: "invalid_syncml" },
    });
    // SAFETY: the failure recorder stores a JSON object with a string reason.
    expect((failures[0].metadata as Row & { reason?: string }).reason).toContain(
      "Invalid SyncML request",
    );
  });

  it("bounds an over-long asserted DeviceID in diagnostics and the audit row", async () => {
    const { backend, db } = await setup();

    const identifier = "A".repeat(256);

    await run(
      backend.windowsRecordFailure!({
        phase: "wstep",
        code: "invalid_token",
        message: "The WSTEP token was rejected",
        tenantToken: undefined,
        identityCertificate: "CN=device-1,OU=org-early",
        deviceId: identifier,
        clientIp: "198.51.100.7",
        userAgent: "Windows MDM/1.0",
      }),
    );

    const bounded = "A".repeat(255);
    const diagnostic = dbRows(db, tableName(schema.windowsFailure)).filter(
      (row) => row.deviceIdentifier === bounded,
    );

    expect(diagnostic).toHaveLength(1);

    const audits = rowsFor(db, "mdm.failure");
    expect(audits).toHaveLength(1);
    expect(audits[0]).toMatchObject({
      organizationId: "org-early",
      targetType: "device",
      targetId: bounded,
      metadata: { deviceIdentifier: bounded, phase: "wstep", code: "invalid_token" },
    });
  });

  it("records a repeated policy rejection once and never calls it a delivery", async () => {
    const { backend, db } = await setup();
    const policy = await run(backend.getWindowsEnrollmentPolicy(""));
    await run(backend.windowsEnroll(enrollmentRequest(policy.authToken, await makeCsr())));
    suppressInventory(db);

    const deviceRow = db.store[tableName(schema.device)][0];
    const commandTable = tableName(schema.deviceCommand);

    (db.store[commandTable] ??= []).push({
      __table: commandTable,
      id: "policy-1",
      organizationId: "org-early",
      deviceId: deviceRow.id,
      requestType: WINDOWS_POLICY_REPLACE_REQUEST_TYPE,
      payload: {
        kind: "Replace",
        locURI: "./Vendor/MSFT/Policy/Config/Test",
        hash: "hash-1",
      },
      status: "sent",
      createdAt: new Date(NOW),
      updatedAt: new Date(NOW),
    });

    const rejection = {
      ...managementRequest,
      statuses: [{ cmdID: "1", cmdRef: "policy-1", data: "500" }],
    };

    await run(backend.windowsManagementCheckin(managementScope, rejection));
    await run(backend.windowsManagementCheckin(managementScope, rejection));

    expect(rowsFor(db, "mdm.failure")).toHaveLength(1);
    expect(rowsFor(db, "mdm.policy_delivered")).toHaveLength(0);
    expect(rowsFor(db, "device.command_failed")).toHaveLength(1);
  });

  it("records a successful command result once", async () => {
    const { backend, db } = await setup();
    const policy = await run(backend.getWindowsEnrollmentPolicy(""));
    await run(backend.windowsEnroll(enrollmentRequest(policy.authToken, await makeCsr())));
    suppressInventory(db);

    const deviceRow = db.store[tableName(schema.device)][0];
    const commandTable = tableName(schema.deviceCommand);

    (db.store[commandTable] ??= []).push({
      __table: commandTable,
      id: "win-command-1",
      organizationId: "org-early",
      deviceId: deviceRow.id,
      requestType: "WindowsSyncML",
      payload: { kind: "Exec", locURI: "./Vendor/MSFT/Test" },
      status: "sent",
      createdAt: new Date(NOW),
      updatedAt: new Date(NOW),
    });

    // Windows reports command outcomes as SyncML statuses in the next
    // management session; that is the real ingress path.
    const status = { cmdID: "1", cmdRef: "win-command-1", data: "200" };

    await run(
      backend.windowsManagementCheckin(managementScope, {
        ...managementRequest,
        statuses: [status],
      }),
    );
    await run(
      backend.windowsManagementCheckin(managementScope, {
        ...managementRequest,
        statuses: [status],
      }),
    );

    const results = rowsFor(db, "mdm.command_result");
    expect(results).toHaveLength(1);
    expect(results[0]).toMatchObject({
      action: "mdm.command_result",
      targetType: "device_command",
      targetId: "win-command-1",
      protocol: "win",
    });
  });
});
