import { describe, expect, it } from "vitest";
import { Effect, Layer } from "effect";
import * as pkijs from "pkijs";
import { ScepService, ScepServiceTag } from "../service.js";
import {
  ScepCaStore,
  ScepChallengeAuthenticator,
  ScepIssuedCertificateStore,
  ScepRepository,
  ScepRepositoryPorts,
} from "../repository.js";
import type {
  ScepAuthentication,
  ScepAuthenticationRequest,
  ScepCaScope,
  ScepIssuedCertificate,
  ScepRepositoryShape,
  ScepStoredCa,
} from "../repository.js";
import { certToPem, pemToCert } from "../pkcs7.js";
import {
  buildPkcsReq,
  buildTestCsr,
  createTestCaCert,
  createTestSignerCert,
  generateKeyPair,
} from "./helpers.js";

if (typeof crypto !== "undefined" && crypto.subtle !== undefined) {
  try {
    pkijs.getEngine();
  } catch {
    pkijs.setEngine("WebCrypto", crypto, crypto.subtle);
  }
}

const scope: ScepCaScope = { organizationId: "tenant-ports" };

const makeCa = async (commonName = "Ports CA"): Promise<ScepStoredCa> => {
  const keyPair = await generateKeyPair();
  const caCert = await createTestCaCert(keyPair, commonName);

  return {
    certPem: certToPem(caCert),
    privateKeyJwk: await crypto.subtle.exportKey("jwk", keyPair.privateKey),
  };
};

const repositoryLayer = (overrides: Partial<ScepRepositoryShape> = {}) =>
  Layer.succeed(
    ScepRepository,
    ScepRepository.of({
      getCa: () => Effect.succeed(null),
      saveCa: (_scope, ca) => Effect.succeed(ca),
      replaceCa: (_scope, ca) => Effect.succeed(ca),
      rotateCa: (_scope, ca) => Effect.succeed(ca),
      trustedCaCertificates: () => Effect.succeed([]),
      listRetiredCa: () => Effect.succeed([]),
      authenticatePkcsReq: () => Effect.void,
      ...overrides,
    }),
  );

const authenticationRequest: ScepAuthenticationRequest = {
  transactionId: "txn-ports",
  renewal: false,
  subject: [],
  signerCertificates: [],
};

describe("SCEP repository ports", () => {
  it("serves GetCACaps without any persistence port", async () => {
    const caps = await Effect.runPromise(
      Effect.gen(function* () {
        const scep = yield* ScepServiceTag;

        return yield* scep.getCaCaps();
      }).pipe(Effect.provide(ScepService)),
    );

    expect(caps).toContain("SHA-256");
    expect(caps).toContain("POSTPKIOperation");
  });

  it("serves GetCACert with only the CA store", async () => {
    const ca = await makeCa("CA store only");
    const caStore = Layer.succeed(
      ScepCaStore,
      ScepCaStore.of({
        getCa: () => Effect.succeed(ca),
        saveCa: (_scope, candidate) => Effect.succeed(candidate),
        replaceCa: (_scope, candidate) => Effect.succeed(candidate),
        rotateCa: (_scope, candidate) => Effect.succeed(candidate),
        trustedCaCertificates: () => Effect.succeed([]),
        listRetiredCa: () => Effect.succeed([]),
      }),
    );

    const result = await Effect.runPromise(
      Effect.gen(function* () {
        const scep = yield* ScepServiceTag;

        return yield* scep.getCaCert(scope);
      }).pipe(Effect.provide(Layer.mergeAll(ScepService, caStore))),
    );

    const expected = new Uint8Array((await pemToCert(ca.certPem)).toSchema().toBER(false));

    expect(result.isPkcs7).toBe(false);
    expect(new Uint8Array(result.raw)).toEqual(expected);
  });

  it("bootstraps a CA through the narrow CA store", async () => {
    const saved: ScepStoredCa[] = [];
    const caStore = Layer.succeed(
      ScepCaStore,
      ScepCaStore.of({
        getCa: () => Effect.succeed(null),
        saveCa: (_scope, candidate) =>
          Effect.sync(() => {
            saved.push(candidate);

            return candidate;
          }),
        replaceCa: (_scope, candidate) => Effect.succeed(candidate),
        rotateCa: (_scope, candidate) => Effect.succeed(candidate),
        trustedCaCertificates: () => Effect.succeed([]),
        listRetiredCa: () => Effect.succeed([]),
      }),
    );

    const result = await Effect.runPromise(
      Effect.gen(function* () {
        const scep = yield* ScepServiceTag;

        return yield* scep.getCaCert(scope);
      }).pipe(Effect.provide(Layer.mergeAll(ScepService, caStore))),
    );

    expect(result.raw.byteLength).toBeGreaterThan(0);
    expect(saved).toHaveLength(1);
    expect(saved[0]?.source).toBe("generated");
    expect(saved[0]?.privateKeyJwk.kty).toBe("RSA");
  });

  it("runs PKIOperation with the three narrow ports and no repository tag", async () => {
    const caKeyPair = await generateKeyPair();
    const caCert = await createTestCaCert(caKeyPair, "Ports PKI CA");
    const caPrivateKeyJwk = await crypto.subtle.exportKey("jwk", caKeyPair.privateKey);

    const deviceKeyPair = await generateKeyPair();
    const signerCert = await createTestSignerCert(deviceKeyPair, "Ports Device");
    const csr = await buildTestCsr(deviceKeyPair, "Ports Device");
    const pkcsReq = await buildPkcsReq(
      csr,
      caCert,
      signerCert,
      deviceKeyPair.privateKey,
      "txn-ports",
      crypto.getRandomValues(new Uint8Array(16)),
      true,
    );

    const recorded: ScepIssuedCertificate[] = [];

    const ports = Layer.mergeAll(
      Layer.succeed(
        ScepCaStore,
        ScepCaStore.of({
          getCa: () =>
            Effect.succeed({ certPem: certToPem(caCert), privateKeyJwk: caPrivateKeyJwk }),
          saveCa: (_scope, candidate) => Effect.succeed(candidate),
          replaceCa: (_scope, candidate) => Effect.succeed(candidate),
          rotateCa: (_scope, candidate) => Effect.succeed(candidate),
          trustedCaCertificates: () => Effect.succeed([certToPem(caCert)]),
          listRetiredCa: () => Effect.succeed([]),
        }),
      ),
      Layer.succeed(
        ScepChallengeAuthenticator,
        ScepChallengeAuthenticator.of({
          authenticatePkcsReq: () => Effect.succeed({ organizationalUnit: scope.organizationId }),
        }),
      ),
      Layer.succeed(
        ScepIssuedCertificateStore,
        ScepIssuedCertificateStore.of({
          recordIssuedCertificate: (certificate) =>
            Effect.sync(() => {
              recorded.push(certificate);
            }),
          findIssuedCertificate: () => Effect.succeed(null),
        }),
      ),
    );

    const response = await Effect.runPromise(
      Effect.gen(function* () {
        const scep = yield* ScepServiceTag;

        return yield* scep.pkiOperation(scope, pkcsReq);
      }).pipe(Effect.provide(Layer.mergeAll(ScepService, ports))),
    );

    expect(response.byteLength).toBeGreaterThan(0);
    expect(recorded).toHaveLength(1);
    expect(recorded[0]).toMatchObject({
      organizationId: scope.organizationId,
      caFingerprintSha256: expect.stringMatching(/^[0-9a-f]{64}$/),
    });
  });

  it("adapts the repository into the CA store port", async () => {
    const ca = await makeCa("Adapted CA");
    const layer = ScepRepositoryPorts.pipe(
      Layer.provide(repositoryLayer({ getCa: () => Effect.succeed(ca) })),
    );

    const result = await Effect.runPromise(
      Effect.gen(function* () {
        const store = yield* ScepCaStore;

        return yield* store.getCa(scope);
      }).pipe(Effect.provide(layer)),
    );

    expect(result).toEqual(ca);
  });

  it("adapts the repository into the challenge authenticator port", async () => {
    const authentication: ScepAuthentication = {
      organizationalUnit: scope.organizationId,
      enrollmentId: "enrollment-1",
    };
    const layer = ScepRepositoryPorts.pipe(
      Layer.provide(
        repositoryLayer({
          authenticatePkcsReq: () => Effect.succeed(authentication),
        }),
      ),
    );

    const result = await Effect.runPromise(
      Effect.gen(function* () {
        const authenticator = yield* ScepChallengeAuthenticator;

        return yield* authenticator.authenticatePkcsReq(scope, authenticationRequest);
      }).pipe(Effect.provide(layer)),
    );

    expect(result).toEqual(authentication);
  });

  it("adapts the repository into the issued-certificate store port", async () => {
    const certificate: ScepIssuedCertificate = {
      serial: "01",
      organizationId: scope.organizationId,
      notAfter: new Date("2027-01-01T00:00:00.000Z"),
    };
    const recorded: ScepIssuedCertificate[] = [];
    const layer = ScepRepositoryPorts.pipe(
      Layer.provide(
        repositoryLayer({
          recordIssuedCertificate: (issued) =>
            Effect.sync(() => {
              recorded.push(issued);
            }),
          findIssuedCertificate: () => Effect.succeed(certificate),
        }),
      ),
    );

    const found = await Effect.runPromise(
      Effect.gen(function* () {
        const store = yield* ScepIssuedCertificateStore;

        const { recordIssuedCertificate, findIssuedCertificate } = store;

        if (!recordIssuedCertificate || !findIssuedCertificate)
          throw new Error("issued-certificate hooks were not adapted");

        yield* recordIssuedCertificate(certificate);

        return yield* findIssuedCertificate(scope, certificate.serial);
      }).pipe(Effect.provide(layer)),
    );

    expect(recorded).toEqual([certificate]);
    expect(found).toEqual(certificate);
  });

  it("keeps issued-certificate persistence optional", async () => {
    const layer = ScepRepositoryPorts.pipe(Layer.provide(repositoryLayer()));

    const store = await Effect.runPromise(
      Effect.gen(function* () {
        return yield* ScepIssuedCertificateStore;
      }).pipe(Effect.provide(layer)),
    );

    expect(store.recordIssuedCertificate).toBeUndefined();
    expect(store.findIssuedCertificate).toBeUndefined();
  });
});
