import { beforeAll, describe, expect, it } from "vitest";
import { createHash } from "node:crypto";
import { Effect, Layer } from "effect";
import { HttpRouter } from "effect/http";
import * as asn1js from "asn1js";
import * as pkijs from "pkijs";
import { pemEncode } from "@mattrax/crypto";
import type { CheckinScope } from "@mattrax/management-backend";
import { MdmOrigin } from "@mattrax/management-backend";
import { AppleMdmConfig } from "../config.js";
import { appleMdmRoutes } from "../handlers.js";
import { AppleMdmServicesLive } from "../service.js";
import { CLIENT_AUTH_EKU_OID, verifyMdmSignature } from "../signature.js";
import { AppleMdmTopic } from "../topic.js";
import { AppleMdmTrust } from "../trust.js";
import { HttpClientTest } from "./httpClient.js";
import { buildAuthenticatePlist, mockManagementBackend } from "./helpers.js";

const origin = "https://test.mattrax.app";
const topic = "com.apple.mgmt.External.test";
const DAY = 24 * 60 * 60 * 1000;
const SHA256_OID = "2.16.840.1.101.3.4.2.1";
const SHA256_WITH_RSA_OID = "1.2.840.113549.1.1.11";
const CONTENT_TYPE_OID = "1.2.840.113549.1.9.3";
const MESSAGE_DIGEST_OID = "1.2.840.113549.1.9.4";

const RSA_ALGORITHM: RsaHashedKeyGenParams = {
  name: "RSASSA-PKCS1-v1_5",
  hash: "SHA-256",
  modulusLength: 2048,
  publicExponent: new Uint8Array([1, 0, 1]),
};

const toArrayBuffer = (bytes: Uint8Array): ArrayBuffer => new Uint8Array(bytes).buffer;

type TestCertificate = {
  readonly cert: pkijs.Certificate;
  readonly keyPair: CryptoKeyPair;
  readonly pem: string;
};

const distinguishedName = (attributes: ReadonlyArray<readonly [string, string]>) =>
  new pkijs.RelativeDistinguishedNames({
    typesAndValues: attributes.map(
      ([type, value]) =>
        new pkijs.AttributeTypeAndValue({
          type: { CN: "2.5.4.3", O: "2.5.4.10", OU: "2.5.4.11" }[type] ?? type,
          value: new asn1js.Utf8String({ value }),
        }),
    ),
  });

let serialCounter = 0;

const createCertificate = async (options: {
  readonly subject: pkijs.RelativeDistinguishedNames;
  readonly issuer: pkijs.RelativeDistinguishedNames;
  readonly publicKey: CryptoKey;
  readonly signingKey: CryptoKey;
  readonly isCa?: boolean;
  readonly clientAuthEku?: boolean;
}): Promise<pkijs.Certificate> => {
  const cert = new pkijs.Certificate();
  const now = Date.now();

  cert.version = 2;
  cert.serialNumber = new asn1js.Integer({ value: ++serialCounter });
  cert.subject = options.subject;
  cert.issuer = options.issuer;
  cert.notBefore.value = new Date(now - DAY);
  cert.notAfter.value = new Date(now + DAY);

  const extensions = [
    new pkijs.Extension({
      extnID: "2.5.29.19",
      critical: true,
      extnValue: new pkijs.BasicConstraints({ cA: options.isCa ?? false }).toSchema().toBER(false),
    }),
  ];

  if (options.clientAuthEku) {
    extensions.push(
      new pkijs.Extension({
        extnID: "2.5.29.37",
        critical: false,
        extnValue: new pkijs.ExtKeyUsage({ keyPurposes: [CLIENT_AUTH_EKU_OID] })
          .toSchema()
          .toBER(false),
      }),
    );
  }

  cert.extensions = extensions;
  await cert.subjectPublicKeyInfo.importKey(options.publicKey);
  await cert.sign(options.signingKey, "SHA-256");

  return cert;
};

const createCa = async (): Promise<TestCertificate> => {
  const keyPair = await crypto.subtle.generateKey(RSA_ALGORITHM, true, ["sign", "verify"] as const);
  const subject = distinguishedName([["CN", "Identity seam test CA"]]);
  const cert = await createCertificate({
    subject,
    issuer: subject,
    publicKey: keyPair.publicKey,
    signingKey: keyPair.privateKey,
    isCa: true,
  });

  return { cert, keyPair, pem: pemEncode("CERTIFICATE", cert.toSchema().toBER(false)) };
};

const createLeaf = async (ca: TestCertificate): Promise<TestCertificate> => {
  const keyPair = await crypto.subtle.generateKey(RSA_ALGORITHM, true, ["sign", "verify"] as const);
  const cert = await createCertificate({
    subject: distinguishedName([
      ["O", "Acme Inc"],
      ["OU", "org-1"],
      ["CN", "Device 1"],
    ]),
    issuer: ca.cert.subject,
    publicKey: keyPair.publicKey,
    signingKey: ca.keyPair.privateKey,
    clientAuthEku: true,
  });

  return { cert, keyPair, pem: pemEncode("CERTIFICATE", cert.toSchema().toBER(false)) };
};

/** A detached CMS SignedData over the exact request body. */
const buildCms = async (leaf: TestCertificate, body: Uint8Array): Promise<string> => {
  const digestAlgorithm = new pkijs.AlgorithmIdentifier({
    algorithmId: SHA256_OID,
    algorithmParams: new asn1js.Null(),
  });
  const signedData = new pkijs.SignedData({
    version: 1,
    digestAlgorithms: [digestAlgorithm],
    encapContentInfo: new pkijs.EncapsulatedContentInfo({
      eContentType: pkijs.ContentInfo.DATA,
    }),
    certificates: [leaf.cert],
    signerInfos: [
      new pkijs.SignerInfo({
        version: 1,
        sid: new pkijs.IssuerAndSerialNumber({
          issuer: leaf.cert.issuer,
          serialNumber: leaf.cert.serialNumber,
        }),
        digestAlgorithm,
        signedAttrs: new pkijs.SignedAndUnsignedAttributes({
          type: 0,
          attributes: [
            new pkijs.Attribute({
              type: CONTENT_TYPE_OID,
              values: [new asn1js.ObjectIdentifier({ value: pkijs.ContentInfo.DATA })],
            }),
            new pkijs.Attribute({
              type: MESSAGE_DIGEST_OID,
              values: [
                new asn1js.OctetString({
                  valueHex: await crypto.subtle.digest("SHA-256", toArrayBuffer(body)),
                }),
              ],
            }),
          ],
        }),
        signatureAlgorithm: new pkijs.AlgorithmIdentifier({
          algorithmId: SHA256_WITH_RSA_OID,
          algorithmParams: new asn1js.Null(),
        }),
      }),
    ],
  });

  await signedData.sign(leaf.keyPair.privateKey, 0, "SHA-256", toArrayBuffer(body));

  const contentInfo = new pkijs.ContentInfo({
    contentType: pkijs.ContentInfo.SIGNED_DATA,
    content: signedData.toSchema(true),
  });

  return Buffer.from(contentInfo.toSchema().toBER(false)).toString("base64");
};

const fingerprint = (cert: pkijs.Certificate): string =>
  createHash("sha256").update(Buffer.from(cert.toSchema().toBER(false))).digest("hex");

const FORGED_SUBJECT = "CN=Attacker,OU=org-attacker";
const FORGED_SERIAL = "deadbeef";
const FORGED_FINGERPRINT = "b".repeat(64);

beforeAll(() => {
  try {
    pkijs.getEngine();
  } catch {
    pkijs.setEngine("WebCrypto", crypto, crypto.subtle);
  }
});

const makeHandler = (options: {
  readonly caPem: string;
  readonly onEvent: (scope: CheckinScope) => void;
}) => {
  const backend = mockManagementBackend({
    appleDeviceEvent: (scope: CheckinScope) =>
      Effect.sync(() => {
        options.onEvent(scope);
      }),
  });

  const serviceLayer = AppleMdmServicesLive.pipe(
    Layer.provideMerge(
      Layer.succeed(
        AppleMdmTrust,
        AppleMdmTrust.of({
          requireSignature: true,
          caCertPems: () => Effect.succeed([options.caPem]),
        }),
      ),
    ),
    Layer.provideMerge(backend),
    Layer.provideMerge(AppleMdmConfig.layer({ origin })),
    Layer.provideMerge(
      Layer.succeed(AppleMdmTopic, AppleMdmTopic.of({ get: Effect.succeed(topic) })),
    ),
  );

  return HttpRouter.toWebHandler(
    appleMdmRoutes.pipe(Layer.provideMerge(serviceLayer), Layer.provideMerge(HttpClientTest)),
  ).handler;
};

const send = async (
  handler: (request: Request) => Promise<Response>,
  options: {
    readonly body: string;
    readonly signature: string;
    readonly subject?: string;
    readonly serial?: string;
    readonly fingerprint?: string;
  },
) =>
  handler(
    new Request(`${origin}/mdm/apple/mdm`, {
      method: "PUT",
      headers: {
        "content-type": "application/x-apple-aspen-mdm",
        "mdm-signature": options.signature,
        ...(options.subject ? { "x-device-identity-certificate": options.subject } : {}),
        ...(options.serial ? { "x-device-identity-certificate-serial": options.serial } : {}),
        ...(options.fingerprint
          ? { "x-device-identity-certificate-sha256": options.fingerprint }
          : {}),
      },
      body: options.body,
    }),
  );

describe("verified request identity seam", () => {
  it("rejects forged identity headers with a valid signature and only gives check-in the verified signer", async () => {
    const ca = await createCa();
    const leaf = await createLeaf(ca);
    const body = buildAuthenticatePlist();
    const signature = await buildCms(leaf, new TextEncoder().encode(body));
    const verified = await verifyMdmSignature({
      signature,
      body: new TextEncoder().encode(body),
      caCertPems: [ca.pem],
    });

    const scopes: CheckinScope[] = [];
    const handler = makeHandler({ caPem: ca.pem, onEvent: (scope) => scopes.push(scope) });

    // A valid CMS plus attacker-chosen identity headers must fail closed: the
    // forwarded headers never become the request identity.
    const forged = await send(handler, {
      body,
      signature,
      subject: FORGED_SUBJECT,
      serial: FORGED_SERIAL,
      fingerprint: FORGED_FINGERPRINT,
    });

    expect(forged.status).toBe(400);
    expect(scopes).toHaveLength(0);

    // The same signature with the ingress-verified identity reaches the
    // check-in service with the signer's values, not the forged ones.
    const verifiedResponse = await send(handler, {
      body,
      signature,
      subject: verified.subject,
      serial: verified.serial,
      fingerprint: verified.fingerprintSha256,
    });

    expect(verifiedResponse.status).toBe(200);
    expect(scopes).toHaveLength(1);
    expect(scopes[0]).toMatchObject({
      udid: "test-udid-123",
      identityCertificate: verified.subject,
      identityCertificateSerial: verified.serial,
      identityCertificateFingerprintSha256: verified.fingerprintSha256,
      mdmOrigin: new MdmOrigin({ url: origin }),
    });
    expect(scopes[0]?.identityCertificateFingerprintSha256).not.toBe(FORGED_FINGERPRINT);
    expect(scopes[0]?.identityCertificateSerial).not.toBe(FORGED_SERIAL);
    expect(scopes[0]?.identityCertificate).not.toBe(FORGED_SUBJECT);
    expect(fingerprint(leaf.cert)).toBe(verified.fingerprintSha256);
  });
});
