/**
 * Just enough X.509 to check an uploaded Apple MDM vendor certificate: its
 * names, validity, public key and extensions, and that its issuer signed it.
 */
import { bitString, children, decodeString, decodeTime, DerError, expectUniversal, oid, parseExact, sequence, TAG_OID, unsignedInteger } from './der';
import type { Tlv } from './der';

export interface NameAttribute {
  readonly type: string;
  readonly value: string;
}

export interface Extension {
  readonly oid: string;
  readonly critical: boolean;
  readonly value: Uint8Array<ArrayBuffer>;
}

export interface Certificate {
  readonly der: Uint8Array<ArrayBuffer>;
  readonly tbs: Uint8Array<ArrayBuffer>;
  readonly signatureAlgorithm: string;
  readonly signature: Uint8Array<ArrayBuffer>;
  /** DER of the issuer and subject Names, compared byte for byte when chaining. */
  readonly issuerDer: Uint8Array<ArrayBuffer>;
  readonly subjectDer: Uint8Array<ArrayBuffer>;
  readonly subject: readonly NameAttribute[];
  readonly notBefore: number;
  readonly notAfter: number;
  /** The whole SubjectPublicKeyInfo. */
  readonly spki: Uint8Array<ArrayBuffer>;
  readonly extensions: readonly Extension[];
}

export const OID_COMMON_NAME = "2.5.4.3";
export const OID_ORGANIZATIONAL_UNIT = "2.5.4.11";
const OID_BASIC_CONSTRAINTS = "2.5.29.19";
const OID_RSA_ENCRYPTION = "1.2.840.113549.1.1.1";
const OID_EC_PUBLIC_KEY = "1.2.840.10045.2.1";

const SIGNATURE_ALGORITHMS: Record<string, { readonly kind: "rsa" | "ecdsa"; readonly hash: string }> = {
  "1.2.840.113549.1.1.11": { kind: "rsa", hash: "SHA-256" },
  "1.2.840.113549.1.1.12": { kind: "rsa", hash: "SHA-384" },
  "1.2.840.113549.1.1.13": { kind: "rsa", hash: "SHA-512" },
  "1.2.840.10045.4.3.2": { kind: "ecdsa", hash: "SHA-256" },
  "1.2.840.10045.4.3.3": { kind: "ecdsa", hash: "SHA-384" },
};

const CURVES: Record<string, { readonly name: string; readonly bytes: number }> = {
  "1.2.840.10045.3.1.7": { name: "P-256", bytes: 32 },
  "1.3.132.0.34": { name: "P-384", bytes: 48 },
};

function algorithmIdentifier(tlv: Tlv): { readonly oid: string; readonly parameters: Tlv | undefined } {
  const fields = sequence(tlv);
  if (fields.length < 1 || fields.length > 2) throw new DerError("invalid AlgorithmIdentifier");
  return { oid: oid(fields[0]), parameters: fields[1] };
}

function parseName(tlv: Tlv): NameAttribute[] {
  const out: NameAttribute[] = [];
  for (const rdn of sequence(tlv)) {
    for (const attribute of children(expectUniversal(rdn, 17, true))) {
      const [type, value] = sequence(attribute);
      if (!type || !value) throw new DerError("invalid name attribute");
      out.push({ type: oid(type), value: decodeString(value) });
    }
  }
  return out;
}

function parseExtensions(tlv: Tlv | undefined): Extension[] {
  // [3] EXPLICIT Extensions
  if (!tlv) return [];
  const [inner] = children(tlv);
  if (!inner) throw new DerError("empty extensions");
  return sequence(inner).map((extension) => {
    const fields = sequence(extension);
    const critical = fields.length === 3;
    if (fields.length < 2 || fields.length > 3) throw new DerError("invalid extension");
    if (critical && (fields[1].tagNumber !== 1 || fields[1].content.length !== 1)) throw new DerError("invalid critical flag");
    const value = fields.at(-1);
    if (!value) throw new DerError("invalid extension");
    return {
      oid: oid(fields[0]),
      critical: critical && fields[1].content[0] !== 0,
      value: expectUniversal(value, 4, false).content,
    };
  });
}

/** Parse a DER X.509 certificate. Throws `DerError` on anything malformed. */
export function parseCertificate(der: Uint8Array<ArrayBuffer>): Certificate {
  const parts = sequence(parseExact(der));
  if (parts.length !== 3) throw new DerError("invalid Certificate");
  const [tbs, signatureAlgorithm, signature] = parts as [Tlv, Tlv, Tlv];
  const fields = sequence(tbs);
  const hasVersion = fields[0]?.tagClass === 2 && fields[0].tagNumber === 0;
  const [, , issuer, validity, subject, spki, ...rest] = hasVersion ? fields.slice(1) : fields;
  if (!issuer || !validity || !subject || !spki) throw new DerError("invalid TBSCertificate");
  const [notBefore, notAfter] = sequence(validity);
  if (!notBefore || !notAfter) throw new DerError("invalid Validity");
  const extensions = rest.find((field) => field.tagClass === 2 && field.tagNumber === 3);
  return {
    der,
    tbs: tbs.raw,
    signatureAlgorithm: algorithmIdentifier(signatureAlgorithm).oid,
    signature: bitString(signature),
    issuerDer: expectUniversal(issuer, 16, true).raw,
    subjectDer: expectUniversal(subject, 16, true).raw,
    subject: parseName(subject),
    notBefore: decodeTime(notBefore),
    notAfter: decodeTime(notAfter),
    spki: expectUniversal(spki, 16, true).raw,
    extensions: parseExtensions(extensions),
  };
}

/** The public key bits of a SubjectPublicKeyInfo, ignoring how its parameters are encoded. */
export function spkiKeyBits(spki: Uint8Array<ArrayBuffer>): { readonly algorithm: string; readonly key: Uint8Array<ArrayBuffer> } {
  const [algorithm, key] = sequence(parseExact(spki));
  if (!algorithm || !key) throw new DerError("invalid SubjectPublicKeyInfo");
  return { algorithm: algorithmIdentifier(algorithm).oid, key: bitString(key) };
}

/** Whether the certificate is marked as a CA in its basic constraints. */
export function isCa(certificate: Certificate): boolean {
  const extension = certificate.extensions.find((item) => item.oid === OID_BASIC_CONSTRAINTS);
  if (!extension) return false;
  const [first] = sequence(parseExact(extension.value));
  return first?.tagClass === 0 && first.tagNumber === 1 && first.content[0] !== 0;
}

export function bytesEqual(left: Uint8Array, right: Uint8Array): boolean {
  if (left.length !== right.length) return false;
  for (let i = 0; i < left.length; i++) if (left[i] !== right[i]) return false;
  return true;
}

/** ECDSA signatures are DER `SEQUENCE { r, s }` in X.509 but fixed-width `r || s` in WebCrypto. */
function ecdsaRawSignature(der: Uint8Array<ArrayBuffer>, size: number): Uint8Array<ArrayBuffer> {
  const [r, s] = sequence(parseExact(der)).map(unsignedInteger);
  if (!r || !s || r.length > size || s.length > size) throw new DerError("invalid ECDSA signature");
  const out = new Uint8Array(size * 2);
  out.set(r, size - r.length);
  out.set(s, size * 2 - s.length);
  return out;
}

/** Whether `issuer` issued `certificate`: the names chain and the issuer's key verifies the signature. */
export async function issuedBy(certificate: Certificate, issuer: Certificate): Promise<boolean> {
  if (!bytesEqual(certificate.issuerDer, issuer.subjectDer)) return false;
  const signature = SIGNATURE_ALGORITHMS[certificate.signatureAlgorithm];
  if (!signature) return false;
  const [algorithm] = sequence(parseExact(issuer.spki));
  const keyAlgorithm = algorithmIdentifier(algorithm);
  if (signature.kind === "rsa") {
    if (keyAlgorithm.oid !== OID_RSA_ENCRYPTION) return false;
    const key = await crypto.subtle.importKey("spki", issuer.spki, { name: "RSASSA-PKCS1-v1_5", hash: signature.hash }, false, [
      "verify",
    ]);
    return crypto.subtle.verify("RSASSA-PKCS1-v1_5", key, certificate.signature, certificate.tbs);
  }
  if (keyAlgorithm.oid !== OID_EC_PUBLIC_KEY || keyAlgorithm.parameters?.tagNumber !== TAG_OID) return false;
  const curve = CURVES[oid(keyAlgorithm.parameters)];
  if (!curve) return false;
  const key = await crypto.subtle.importKey("spki", issuer.spki, { name: "ECDSA", namedCurve: curve.name }, false, ["verify"]);
  return crypto.subtle.verify(
    { name: "ECDSA", hash: signature.hash },
    key,
    ecdsaRawSignature(certificate.signature, curve.bytes),
    certificate.tbs,
  );
}