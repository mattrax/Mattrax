/**
 * Apple MDM vendor signing for Apple Push certificate requests.
 *
 * Apple only issues an MDM push certificate for a CSR that an MDM vendor has
 * signed. The vendor signs the tenant's CSR DER with its private key
 * (PKCS#1 v1.5, SHA-256) and wraps the CSR, signature and vendor certificate
 * chain in a plist that the tenant uploads to Apple's Push Certificates Portal.
 */
import {
  bitString,
  concat,
  DerError,
  encode,
  expectUniversal,
  oid,
  parseExact,
  sequence,
  TAG_INTEGER,
  type Tlv,
  unsignedInteger,
} from "./der";

export const MIN_RSA_BITS = 2048;
export const MAX_CSR_DER_BYTES = 16 * 1024;

const RSA_ENCRYPTION_OID = "1.2.840.113549.1.1.1";

/** RSA PKCS#1 v1.5 signature algorithms a CSR may be signed with. */
const CSR_SIGNATURE_HASHES: Record<string, string> = {
  "1.2.840.113549.1.1.5": "SHA-1",
  "1.2.840.113549.1.1.11": "SHA-256",
  "1.2.840.113549.1.1.12": "SHA-384",
  "1.2.840.113549.1.1.13": "SHA-512",
};

export const APPLE_WWDR_CA_PEM = `-----BEGIN CERTIFICATE-----
MIIEUTCCAzmgAwIBAgIQfK9pCiW3Of57m0R6wXjF7jANBgkqhkiG9w0BAQsFADBi
MQswCQYDVQQGEwJVUzETMBEGA1UEChMKQXBwbGUgSW5jLjEmMCQGA1UECxMdQXBw
bGUgQ2VydGlmaWNhdGlvbiBBdXRob3JpdHkxFjAUBgNVBAMTDUFwcGxlIFJvb3Qg
Q0EwHhcNMjAwMjE5MTgxMzQ3WhcNMzAwMjIwMDAwMDAwWjB1MUQwQgYDVQQDDDtB
cHBsZSBXb3JsZHdpZGUgRGV2ZWxvcGVyIFJlbGF0aW9ucyBDZXJ0aWZpY2F0aW9u
IEF1dGhvcml0eTELMAkGA1UECwwCRzMxEzARBgNVBAoMCkFwcGxlIEluYy4xCzAJ
BgNVBAYTAlVTMIIBIjANBgkqhkiG9w0BAQEFAAOCAQ8AMIIBCgKCAQEA2PWJ/KhZ
C4fHTJEuLVaQ03gdpDDppUjvC0O/LYT7JF1FG+XrWTYSXFRknmxiLbTGl8rMPPbW
BpH85QKmHGq0edVny6zpPwcR4YS8Rx1mjjmi6LRJ7TrS4RBgeo6TjMrA2gzAg9Dj
+ZHWp4zIwXPirkbRYp2SqJBgN31ols2N4Pyb+ni743uvLRfdW/6AWSN1F7gSwe0b
5TTO/iK1nkmw5VW/j4SiPKi6xYaVFuQAyZ8D0MyzOhZ71gVcnetHrg21LYwOaU1A
0EtMOwSejSGxrC5DVDDOwYqGlJhL32oNP/77HK6XF8J4CjDgXx9UO0m3JQAaN4LS
VpelUkl8YDib7wIDAQABo4HvMIHsMBIGA1UdEwEB/wQIMAYBAf8CAQAwHwYDVR0j
BBgwFoAUK9BpR5R2Cf70a40uQKb3R01/CF4wRAYIKwYBBQUHAQEEODA2MDQGCCsG
AQUFBzABhihodHRwOi8vb2NzcC5hcHBsZS5jb20vb2NzcDAzLWFwcGxlcm9vdGNh
MC4GA1UdHwQnMCUwI6AhoB+GHWh0dHA6Ly9jcmwuYXBwbGUuY29tL3Jvb3QuY3Js
MB0GA1UdDgQWBBQJ/sAVkPmvZAqSErkmKGMMl+ynsjAOBgNVHQ8BAf8EBAMCAQYw
EAYKKoZIhvdjZAYCAQQCBQAwDQYJKoZIhvcNAQELBQADggEBAK1lE+j24IF3RAJH
Qr5fpTkg6mKp/cWQyXMT1Z6b0KoPjY3L7QHPbChAW8dVJEH4/M/BtSPp3Ozxb8qA
HXfCxGFJJWevD8o5Ja3T43rMMygNDi6hV0Bz+uZcrgZRKe3jhQxPYdwyFot30ETK
XXIDMUacrptAGvr04NM++i+MZp+XxFRZ79JI9AeZSWBZGcfdlNHAwWx/eCHvDOs7
bJmCS1JgOLU5gm3sUjFTvg+RTElJdI+mUcuER04ddSduvfnSXPN/wmwLCTbiZOTC
NwMUGdXqapSqqdv+9poIZ4vvK7iqF0mDr8/LvOnP6pVxsLRFoszlh6oKw0E6eVza
UDSdlTs=
-----END CERTIFICATE-----`;

export const APPLE_ROOT_CA_PEM = `-----BEGIN CERTIFICATE-----
MIIEuzCCA6OgAwIBAgIBAjANBgkqhkiG9w0BAQUFADBiMQswCQYDVQQGEwJVUzET
MBEGA1UEChMKQXBwbGUgSW5jLjEmMCQGA1UECxMdQXBwbGUgQ2VydGlmaWNhdGlv
biBBdXRob3JpdHkxFjAUBgNVBAMTDUFwcGxlIFJvb3QgQ0EwHhcNMDYwNDI1MjE0
MDM2WhcNMzUwMjA5MjE0MDM2WjBiMQswCQYDVQQGEwJVUzETMBEGA1UEChMKQXBw
bGUgSW5jLjEmMCQGA1UECxMdQXBwbGUgQ2VydGlmaWNhdGlvbiBBdXRob3JpdHkx
FjAUBgNVBAMTDUFwcGxlIFJvb3QgQ0EwggEiMA0GCSqGSIb3DQEBAQUAA4IBDwAw
ggEKAoIBAQDkkakJH5HbHkdQ6wXtXnmELes2oldMVeyLGYne+Uts9QerIjAC6Bg+
+FAJ039BqJj50cpmnCRrEdCju+QbKsMflZ56DKRHi1vUFjczy8QPTc4UadHJGXL1
XQ7Vf1+b8iUDulWPTV0N8WQ1IxVLFVkds5T39pyez1C6wVhQZ48ItCD3y6wsIG9w
tj8BMIy3Q88PnT3zK0koGsj+zrW5DtleHNbLPbU6rfQPDgCSC7EhFi501TwN22IW
q6NxkkdTVcGvL0Gz+PvjcM3mo0xFfh9Ma1CWQYnEdGILEINBhzOKgbEwWOxaBDKM
aLOPHd5lc/9nXmW8Sdh2nzMUZaF3lMktAgMBAAGjggF6MIIBdjAOBgNVHQ8BAf8E
BAMCAQYwDwYDVR0TAQH/BAUwAwEB/zAdBgNVHQ4EFgQUK9BpR5R2Cf70a40uQKb3
R01/CF4wHwYDVR0jBBgwFoAUK9BpR5R2Cf70a40uQKb3R01/CF4wggERBgNVHSAE
ggEIMIIBBDCCAQAGCSqGSIb3Y2QFATCB8jAqBggrBgEFBQcCARYeaHR0cHM6Ly93
d3cuYXBwbGUuY29tL2FwcGxlY2EvMIHDBggrBgEFBQcCAjCBthqBs1JlbGlhbmNl
IG9uIHRoaXMgY2VydGlmaWNhdGUgYnkgYW55IHBhcnR5IGFzc3VtZXMgYWNjZXB0
YW5jZSBvZiB0aGUgdGhlbiBhcHBsaWNhYmxlIHN0YW5kYXJkIHRlcm1zIGFuZCBj
b25kaXRpb25zIG9mIHVzZSwgY2VydGlmaWNhdGUgcG9saWN5IGFuZCBjZXJ0aWZp
Y2F0aW9uIHByYWN0aWNlIHN0YXRlbWVudHMuMA0GCSqGSIb3DQEBBQUAA4IBAQBc
NplMLXi37Yyb3PN3m/J20ncwT8EfhYOFG5k9RzfyqZtAjizUsZAS2L70c5vu0mQP
y3lPNNiiPvl4/2vIB+x9OYOLUyDTOMSxv5pPCmv/K/xZpwUJfBdAVhEedNO3iyM7
R6PVbyTi69G3cN8PReEnyvFteO3ntRcXqNx+IjXKJdXZD9Zr1KIkIxH3oayPc4Fg
xhtbCS+SsvhESPBgOJ4V9T0mZyCKM2r3DYLP3uujL/lTaltkwGMzd/c6ByxW69oP
IQ7aunMZT7XZNn/Bh1XZp5m5MkL72NVxnn6hUrcbvZNCJBIqxw8dtk2cXmPIS4AX
UKqK1drk/NAJBzewdXUh
-----END CERTIFICATE-----`;

export class InvalidCsr extends Error {}

/** Algorithm OID of an AlgorithmIdentifier. */
function algorithmOid(tlv: Tlv): string {
  const fields = sequence(tlv);
  if (fields.length < 1 || fields.length > 2) throw new DerError("invalid AlgorithmIdentifier");
  return oid(fields[0]!);
}

/** Bit length of the RSA modulus in a SubjectPublicKeyInfo. */
function rsaModulusBits(spki: Tlv): number {
  const fields = sequence(spki);
  if (fields.length !== 2) throw new DerError("invalid SubjectPublicKeyInfo");
  if (algorithmOid(fields[0]!) !== RSA_ENCRYPTION_OID) {
    throw new InvalidCsr("only RSA public keys are supported");
  }
  const key = sequence(parseExact(bitString(fields[1]!)));
  if (key.length !== 2) throw new DerError("invalid RSAPublicKey");
  const modulus = unsignedInteger(key[0]!);
  unsignedInteger(key[1]!);
  if (modulus.every((byte) => byte === 0)) throw new DerError("zero RSA modulus");
  return modulus.length * 8 - Math.clz32(modulus[0]!) + 24;
}

/**
 * Check that `csrDer` is a PKCS#10 CSR for an RSA key of at least
 * `minBits` bits whose self-signature verifies.
 */
export async function validateRsaCsr(csrDer: Uint8Array<ArrayBuffer>, minBits = MIN_RSA_BITS): Promise<void> {
  if (csrDer.length > MAX_CSR_DER_BYTES) throw new InvalidCsr("CSR exceeds 16 KiB");
  try {
    const parts = sequence(parseExact(csrDer));
    if (parts.length !== 3) throw new InvalidCsr("CertificationRequest must have three fields");
    const [info, signatureAlgorithm, signatureValue] = parts as [Tlv, Tlv, Tlv];
    const fields = sequence(info);
    if (fields.length < 3 || fields.length > 4) throw new InvalidCsr("invalid CertificationRequestInfo");
    const version = unsignedInteger(fields[0]!);
    if (version.length !== 1 || version[0] !== 0) throw new InvalidCsr("unsupported CSR version");
    expectUniversal(fields[1]!, 16, true);
    const spki = expectUniversal(fields[2]!, 16, true);
    const attributes = fields[3];
    if (attributes && (attributes.tagClass !== 2 || attributes.tagNumber !== 0 || !attributes.constructed)) {
      throw new InvalidCsr("invalid CSR attributes");
    }

    const bits = rsaModulusBits(spki);
    if (bits < minBits) throw new InvalidCsr(`RSA modulus is ${bits} bits, minimum is ${minBits}`);

    const hash = CSR_SIGNATURE_HASHES[algorithmOid(signatureAlgorithm)];
    if (!hash) throw new InvalidCsr("unsupported CSR signature algorithm");
    const publicKey = await crypto.subtle.importKey(
      "spki",
      spki.raw,
      { name: "RSASSA-PKCS1-v1_5", hash },
      false,
      ["verify"],
    );
    const valid = await crypto.subtle.verify("RSASSA-PKCS1-v1_5", publicKey, bitString(signatureValue), info.raw);
    if (!valid) throw new InvalidCsr("CSR signature does not verify");
  } catch (error) {
    if (error instanceof InvalidCsr) throw error;
    throw new InvalidCsr(error instanceof Error ? error.message : "invalid CSR");
  }
}

interface PemBlock {
  readonly label: string;
  readonly der: Uint8Array<ArrayBuffer>;
}

/** Decode every PEM block in `pem`. */
export function decodePem(pem: string): PemBlock[] {
  const blocks: PemBlock[] = [];
  const pattern = /-----BEGIN ([A-Z0-9 ]+)-----([\s\S]*?)-----END \1-----/g;
  for (const match of pem.matchAll(pattern)) {
    blocks.push({ label: match[1]!, der: base64ToBytes(match[2]!.replace(/\s+/g, "")) });
  }
  return blocks;
}

function encodePem(label: string, der: Uint8Array<ArrayBuffer>): string {
  const lines = bytesToBase64(der).match(/.{1,64}/g) ?? [];
  return `-----BEGIN ${label}-----\n${lines.join("\n")}\n-----END ${label}-----`;
}

/** The SubjectPublicKeyInfo of an X.509 certificate. */
function certificateSpki(certDer: Uint8Array<ArrayBuffer>): Uint8Array<ArrayBuffer> {
  const certificate = sequence(parseExact(certDer));
  if (certificate.length !== 3) throw new DerError("invalid Certificate");
  const tbs = sequence(certificate[0]!);
  // TBSCertificate: [0] version (optional), serialNumber, signature, issuer,
  // validity, subject, subjectPublicKeyInfo, ...
  const offset = tbs[0]!.tagClass === 2 && tbs[0]!.tagNumber === 0 ? 1 : 0;
  const spki = tbs[offset + 5];
  if (!spki) throw new DerError("certificate has no public key");
  return expectUniversal(spki, 16, true).raw;
}

const RSA_ALGORITHM_IDENTIFIER = new Uint8Array([
  0x30, 0x0d, 0x06, 0x09, 0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x01, 0x05, 0x00,
]);

/** Wrap a PKCS#1 RSAPrivateKey in PKCS#8 so WebCrypto can import it. */
function pkcs1ToPkcs8(pkcs1: Uint8Array<ArrayBuffer>): Uint8Array<ArrayBuffer> {
  const version = encode(TAG_INTEGER, new Uint8Array([0]));
  return encode(0x30, concat(version, RSA_ALGORITHM_IDENTIFIER, encode(0x04, pkcs1)));
}

/**
 * The Apple MDM vendor certificate and private key. Construct it with
 * {@link VendorIdentity.fromPem}, which checks that the two match.
 */
export class VendorIdentity {
  private constructor(
    private readonly certificateDer: Uint8Array<ArrayBuffer>,
    private readonly key: CryptoKey,
  ) {}

  static async fromPem(certificatePem: string, keyPem: string): Promise<VendorIdentity> {
    const certificate = decodePem(certificatePem).find((block) => block.label === "CERTIFICATE");
    if (!certificate) throw new Error("vendor certificate is not a PEM certificate");
    const keyBlock = decodePem(keyPem).find(
      (block) => block.label === "PRIVATE KEY" || block.label === "RSA PRIVATE KEY",
    );
    if (!keyBlock) throw new Error("vendor key is not a PEM RSA private key");
    const pkcs8 = keyBlock.label === "RSA PRIVATE KEY" ? pkcs1ToPkcs8(keyBlock.der) : keyBlock.der;

    const algorithm = { name: "RSASSA-PKCS1-v1_5", hash: "SHA-256" };
    const key = await crypto.subtle.importKey("pkcs8", pkcs8, algorithm, true, ["sign"]);
    const publicKey = await crypto.subtle.importKey(
      "spki",
      certificateSpki(certificate.der),
      algorithm,
      true,
      ["verify"],
    );
    const [privateJwk, publicJwk] = await Promise.all([
      crypto.subtle.exportKey("jwk", key),
      crypto.subtle.exportKey("jwk", publicKey),
    ]);
    if (privateJwk.n !== publicJwk.n || privateJwk.e !== publicJwk.e) {
      throw new Error("vendor key does not match the vendor certificate");
    }
    return new VendorIdentity(certificate.der, key);
  }

  /** The vendor certificate followed by Apple's WWDR intermediate and root. */
  chainPem(): string {
    return [encodePem("CERTIFICATE", this.certificateDer), APPLE_WWDR_CA_PEM, APPLE_ROOT_CA_PEM].join("\n");
  }

  /** Sign `csrDer` and build the plist uploaded to Apple's Push Certificates Portal. */
  async signPushCsr(csrDer: Uint8Array<ArrayBuffer>): Promise<Uint8Array<ArrayBuffer>> {
    const signature = new Uint8Array(await crypto.subtle.sign("RSASSA-PKCS1-v1_5", this.key, csrDer));
    return new TextEncoder().encode(pushCsrPlist(this.chainPem(), csrDer, signature));
  }
}

function escapeXml(value: string): string {
  return value.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;");
}

/** The XML plist Apple expects for a vendor-signed push certificate request. */
export function pushCsrPlist(chainPem: string, csrDer: Uint8Array<ArrayBuffer>, signature: Uint8Array<ArrayBuffer>): string {
  return [
    '<?xml version="1.0" encoding="UTF-8"?>',
    '<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">',
    '<plist version="1.0">',
    "<dict>",
    "\t<key>PushCertCertificateChain</key>",
    `\t<string>${escapeXml(chainPem)}</string>`,
    "\t<key>PushCertRequestCSR</key>",
    `\t<data>${bytesToBase64(csrDer)}</data>`,
    "\t<key>PushCertSignature</key>",
    `\t<data>${bytesToBase64(signature)}</data>`,
    "</dict>",
    "</plist>",
    "",
  ].join("\n");
}

export function bytesToBase64(bytes: Uint8Array<ArrayBuffer>): string {
  let binary = "";
  for (let i = 0; i < bytes.length; i += 0x8000) {
    binary += String.fromCharCode(...bytes.subarray(i, i + 0x8000));
  }
  return btoa(binary);
}

/** Decode standard base64. Throws on invalid input. */
export function base64ToBytes(value: string): Uint8Array<ArrayBuffer> {
  const binary = atob(value);
  const out = new Uint8Array(binary.length);
  for (let i = 0; i < binary.length; i++) out[i] = binary.charCodeAt(i);
  return out;
}
