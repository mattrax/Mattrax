import { Effect } from "effect";
import { describe, expect, it } from "vitest";
import type { EnterpriseDb } from "@mattrax/enterprise-core";
import { createEscrowCertificate, pemEncode } from "@mattrax/scep";
import { EscrowKeyError, uploadTenantEscrowKey } from "@mattrax/enterprise-backend";

const authSecret = "fde-escrow-test-secret";

/** The database is never reached by the validation failures under test. */
const unusedDb = {} as EnterpriseDb;

const escrowKeyPair = async (commonName: string) => {
  const keyPair = await crypto.subtle.generateKey(
    {
      name: "RSASSA-PKCS1-v1_5",
      modulusLength: 2048,
      publicExponent: new Uint8Array([1, 0, 1]),
      hash: "SHA-256",
    },
    true,
    ["sign", "verify"],
  );

  const certificate = await createEscrowCertificate(keyPair, commonName);
  const certificatePem = pemEncode("CERTIFICATE", certificate.toSchema().toBER(false));
  const pkcs8 = await crypto.subtle.exportKey("pkcs8", keyPair.privateKey);

  return { certificatePem, privateKeyPem: pemEncode("PRIVATE KEY", pkcs8) };
};

const failure = (certificatePem: string, privateKeyPem: string) =>
  Effect.runPromise(
    uploadTenantEscrowKey({
      db: unusedDb,
      organizationId: "tenant-1",
      certificatePem,
      privateKeyPem,
      authSecret,
    }).pipe(Effect.flip),
  );

describe("FileVault escrow key failures", () => {
  it("reports an unusable certificate as a tagged failure", async () => {
    const error = await failure("not a certificate", "not a key");

    expect(error).toBeInstanceOf(EscrowKeyError);
    if (!(error instanceof EscrowKeyError)) throw error;

    expect(error._tag).toBe("EscrowKeyError");
    expect(error.message).toContain("not a valid PEM certificate");
  });

  it("reports a mismatched certificate and key as a tagged failure", async () => {
    const certificate = await escrowKeyPair("Escrow certificate");
    const otherKey = await escrowKeyPair("Other certificate");
    const error = await failure(certificate.certificatePem, otherKey.privateKeyPem);

    expect(error).toBeInstanceOf(EscrowKeyError);
    if (!(error instanceof EscrowKeyError)) throw error;

    expect(error._tag).toBe("EscrowKeyError");
  });
});
