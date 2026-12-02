import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import { Effect, Schema } from "effect";
import * as pkijs from "pkijs";
import { parsePlist } from "@mattrax/plist";
import { pemDecode, pemEncode, toArrayBuffer } from "@mattrax/crypto";
import {
  APPLE_ROOT_CA,
  APPLE_WORLDWIDE_DEVELOPER_RELATIONS_AUTHORITIES,
  APPLE_WORLDWIDE_DEVELOPER_RELATIONS_CERTIFICATION_AUTHORITY,
} from "../appleCerts.js";
import {
  apnsVendorCertificateValidity,
  buildApnsCsr,
  buildApnsCsrPlist,
  createApnsCsrDer,
  exportApnsKeyJwk,
  inspectApnsCsr,
  sanitizeApnsVendorCertificate,
  validateApnsVendorIdentity,
  verifyApnsCsrSignature,
} from "../csr.js";
import { createTestApnsCertificate, createTestApnsKeys } from "./helpers.js";

const CsrPlist = Schema.Struct({
  PushCertCertificateChain: Schema.String,
  PushCertRequestCSR: Schema.String,
  PushCertSignature: Schema.String,
});

const decodePlist = async (base64: string) => {
  const xml = atob(base64);

  return Schema.decodeUnknownSync(CsrPlist)(await Effect.runPromise(parsePlist(xml)));
};

describe("Apple vendor authorities", () => {
  it("ships every WWDR intermediate a vendor certificate can chain to", async () => {
    const names = APPLE_WORLDWIDE_DEVELOPER_RELATIONS_AUTHORITIES.map(
      (authority) => authority.name,
    );

    expect(names).toEqual(["G2", "G3", "G4", "G5", "G6"]);

    for (const authority of APPLE_WORLDWIDE_DEVELOPER_RELATIONS_AUTHORITIES) {
      const intermediate = pkijs.Certificate.fromBER(
        pemDecode("CERTIFICATE", authority.certificatePem),
      );
      const root = pkijs.Certificate.fromBER(pemDecode("CERTIFICATE", authority.rootPem));

      expect(intermediate.subject.typesAndValues.length).toBeGreaterThan(0);
      expect(root.subject.typesAndValues.length).toBeGreaterThan(0);
      // Apple rotates these; an expired embedded root would make a real vendor
      // certificate look self-signed and disable vendor signing.
      expect(intermediate.notAfter.value.getTime()).toBeGreaterThan(Date.now());
      expect(root.notAfter.value.getTime()).toBeGreaterThan(Date.now());
      // A mispaired root must fail here, not in production.
      expect(await intermediate.verify(root)).toBe(true);
    }
  });
});

describe("APNs CSR generation", () => {
  it("creates a PKCS#10 request with the tenant subject", async () => {
    const keyPair = await createTestApnsKeys();

    const der = await createApnsCsrDer(keyPair, {
      organization: "Acme",
      organizationalUnit: "tenant-123",
    });

    const csr = pkijs.CertificationRequest.fromBER(der);
    const attributes = csr.subject.typesAndValues;
    expect(attributes.find((a) => a.type === "2.5.4.10")).toBeDefined();
    expect(attributes.find((a) => a.type === "2.5.4.11")).toBeDefined();
    expect(der.byteLength).toBeGreaterThan(0);
  });

  it("builds the Apple plist without a vendor certificate", async () => {
    const keyPair = await createTestApnsKeys();

    const result = await buildApnsCsr({
      keyPair,
      subject: { organization: "Acme", organizationalUnit: "tenant-123" },
    });

    const plist = await decodePlist(result.plist);
    expect(plist.PushCertCertificateChain).toBe("");
    expect(plist.PushCertSignature).toBe("");

    const der = Uint8Array.from(atob(plist.PushCertRequestCSR), (c) => c.charCodeAt(0));
    const csr = pkijs.CertificationRequest.fromBER(toArrayBuffer(der));
    expect(csr.subject.typesAndValues.length).toBeGreaterThan(0);

    // The key returned alongside the CSR is the one that must be stored.
    const jwk = await exportApnsKeyJwk(keyPair.privateKey);
    expect(result.privateKeyJwk.n).toBe(jwk.n);
  });

  it("signs the CSR and includes the Apple chain when a vendor key is configured", async () => {
    const keyPair = await createTestApnsKeys();
    const vendorKeys = await createTestApnsKeys();

    const vendor = await createTestApnsCertificate({
      keyPair: vendorKeys,
      topic: "com.apple.mgmt.External.vendor",
      commonName: "MDM Vendor",
    });

    const vendorKeyPem = pemEncode(
      "PRIVATE KEY",
      await crypto.subtle.exportKey("pkcs8", vendorKeys.privateKey),
    );

    const result = await buildApnsCsr({
      keyPair,
      subject: { organization: "Acme", organizationalUnit: "tenant-123" },
      vendor: { certificatePem: vendor.pem, privateKeyPem: vendorKeyPem },
    });

    const plist = await decodePlist(result.plist);
    expect(plist.PushCertSignature).not.toBe("");
    expect(plist.PushCertCertificateChain).toContain(
      APPLE_WORLDWIDE_DEVELOPER_RELATIONS_CERTIFICATION_AUTHORITY.split("\n")[0].trim(),
    );
    expect(plist.PushCertCertificateChain).toContain(APPLE_ROOT_CA.split("\n")[0].trim());
    expect(plist.PushCertCertificateChain).toContain(vendor.pem.trim().split("\n")[0]);

    const signature = Uint8Array.from(atob(plist.PushCertSignature), (c) => c.charCodeAt(0));

    const csrDer = Uint8Array.from(atob(plist.PushCertRequestCSR), (c) => c.charCodeAt(0));

    const publicKey = await vendor.certificate.getPublicKey();

    const valid = await crypto.subtle.verify(
      { name: "RSASSA-PKCS1-v1_5" },
      publicKey,
      signature,
      csrDer,
    );

    expect(valid).toBe(true);
  });

  it("signs an externally generated CSR without its private key", async () => {
    const fixture = readFileSync(
      new URL("./fixtures/apns-csr.base64", import.meta.url),
      "utf8",
    ).trim();
    const csrDer = toArrayBuffer(Uint8Array.from(atob(fixture), (char) => char.charCodeAt(0)));

    const subject = await inspectApnsCsr(csrDer);
    expect(subject).toEqual({ organization: "Acme", organizationalUnit: "tenant-fixture" });

    const vendorKeys = await createTestApnsKeys();
    const vendor = await createTestApnsCertificate({
      keyPair: vendorKeys,
      topic: "com.apple.mgmt.External.vendor",
      commonName: "MDM Vendor",
    });
    const result = await buildApnsCsrPlist(csrDer, {
      certificatePem: vendor.pem,
      privateKeyPem: pemEncode(
        "PRIVATE KEY",
        await crypto.subtle.exportKey("pkcs8", vendorKeys.privateKey),
      ),
    });

    const plist = await decodePlist(result.plist);
    expect(plist.PushCertRequestCSR).toBe(fixture);
    expect(plist.PushCertSignature).not.toBe("");

    const bytes = Uint8Array.from(atob(plist.PushCertSignature), (char) => char.charCodeAt(0));
    const publicKey = await vendor.certificate.getPublicKey();

    expect(
      await crypto.subtle.verify({ name: "RSASSA-PKCS1-v1_5" }, publicKey, bytes, csrDer),
    ).toBe(true);
    expect(result).not.toHaveProperty("privateKeyJwk");
  });

  it("rejects a tampered CSR and reports the vendor certificate validity", async () => {
    const fixture = readFileSync(
      new URL("./fixtures/apns-csr.base64", import.meta.url),
      "utf8",
    ).trim();
    const bytes = Uint8Array.from(atob(fixture), (char) => char.charCodeAt(0));
    const tampered = new Uint8Array(bytes);

    tampered[tampered.length - 1] ^= 0xff;

    await expect(inspectApnsCsr(toArrayBuffer(tampered))).rejects.toThrow(
      "The APNs CSR signature is invalid",
    );

    const vendorKeys = await createTestApnsKeys();
    const vendor = await createTestApnsCertificate({
      keyPair: vendorKeys,
      topic: "com.apple.mgmt.External.vendor",
      commonName: "MDM Vendor",
    });

    await expect(apnsVendorCertificateValidity(vendor.pem)).resolves.toMatchObject({
      notBefore: expect.any(Date),
      notAfter: expect.any(Date),
    });
  });

  it("rejects an undersized RSA CSR", async () => {
    const weak = await crypto.subtle.generateKey(
      {
        name: "RSASSA-PKCS1-v1_5",
        hash: "SHA-256",
        modulusLength: 1024,
        publicExponent: new Uint8Array([1, 0, 1]),
      } satisfies RsaHashedKeyGenParams,
      true,
      ["sign", "verify"],
    );
    const csrDer = await createApnsCsrDer(weak, {
      organization: "Acme",
      organizationalUnit: "tenant-weak",
    });

    await expect(inspectApnsCsr(csrDer)).rejects.toThrow("modulus is too small");
  });

  it("rejects a combined certificate and private key PEM", async () => {
    const vendorKeys = await createTestApnsKeys();
    const vendor = await createTestApnsCertificate({
      keyPair: vendorKeys,
      topic: "com.apple.mgmt.External.vendor",
      commonName: "MDM Vendor",
    });
    const privateKeyPem = pemEncode(
      "PRIVATE KEY",
      await crypto.subtle.exportKey("pkcs8", vendorKeys.privateKey),
    );

    await expect(
      sanitizeApnsVendorCertificate(`${vendor.pem}\n${privateKeyPem}`),
    ).rejects.toThrow("must not contain a private key");

    const keyPair = await createTestApnsKeys();
    const csrDer = await createApnsCsrDer(keyPair, {
      organization: "Acme",
      organizationalUnit: "tenant-123",
    });

    await expect(
      buildApnsCsrPlist(csrDer, {
        certificatePem: `${vendor.pem}\n${privateKeyPem}`,
        privateKeyPem,
      }),
    ).rejects.toThrow("must not contain a private key");
  });

  it("validates the vendor key pairing and verifies a returned signature", async () => {
    const vendorKeys = await createTestApnsKeys();
    const vendor = await createTestApnsCertificate({
      keyPair: vendorKeys,
      topic: "com.apple.mgmt.External.vendor",
      commonName: "MDM Vendor",
    });
    const privateKeyPem = pemEncode(
      "PRIVATE KEY",
      await crypto.subtle.exportKey("pkcs8", vendorKeys.privateKey),
    );

    // A self-signed fixture is rejected in production mode.
    await expect(
      validateApnsVendorIdentity({ certificatePem: vendor.pem, privateKeyPem }),
    ).rejects.toThrow("not issued by Apple WWDR");

    const identity = await validateApnsVendorIdentity(
      { certificatePem: vendor.pem, privateKeyPem },
      { allowSelfSigned: true },
    );
    expect(identity.thumbprint).toMatch(/^[0-9a-f]{64}$/);

    const other = await createTestApnsKeys();
    await expect(
      validateApnsVendorIdentity(
        {
          certificatePem: vendor.pem,
          privateKeyPem: pemEncode(
            "PRIVATE KEY",
            await crypto.subtle.exportKey("pkcs8", other.privateKey),
          ),
        },
        { allowSelfSigned: true },
      ),
    ).rejects.toThrow("does not match");

    const keyPair = await createTestApnsKeys();
    const csrDer = await createApnsCsrDer(keyPair, {
      organization: "Acme",
      organizationalUnit: "tenant-123",
    });
    const plist = await buildApnsCsrPlist(csrDer, {
      certificatePem: vendor.pem,
      privateKeyPem,
    });

    await expect(
      verifyApnsCsrSignature({
        csrDer,
        signature: plist.signature,
        certificateChain: plist.certificateChain,
      }),
    ).resolves.toBe(true);
    await expect(
      verifyApnsCsrSignature({
        csrDer,
        signature: plist.signature,
        certificateChain: APPLE_ROOT_CA,
      }),
    ).resolves.toBe(false);
  });
});
