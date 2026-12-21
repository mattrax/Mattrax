/**
 * Request signing for Mattrax Services: the canonical string a request's
 * ML-DSA-65 signature covers, key fingerprints and verification. The Rust
 * signer in crates/services-sdk must build the same string; both sides test
 * against crates/services-sdk/tests/fixtures/request_signature.json.
 */

/** Separates these signatures from any other use of the key, so ML-DSA's context stays empty. */
export const SIGNATURE_DOMAIN = "MATTRAX-SERVICES-SIG-V1";
/** Raw ML-DSA-65 public keys are always this long. */
export const ML_DSA_65_PUBLIC_KEY_BYTES = 1952;
export const ML_DSA_65_SIGNATURE_BYTES = 3309;
/** A request whose timestamp is further off than this is rejected. */
export const SIGNATURE_WINDOW_SECONDS = 5 * 60;

export const HEADER_KEY_ID = "x-mattrax-key-id";
export const HEADER_REQUEST_ID = "x-mattrax-request-id";
export const HEADER_TIMESTAMP = "x-mattrax-timestamp";
export const HEADER_SERVER_VERSION = "x-mattrax-server-version";
export const HEADER_BILLING_STATUS = "mattrax-billing-status";
const AUTHORIZATION_PREFIX = "Mattrax-Signature ml-dsa-65=";

export interface SignedFields {
  readonly method: string;
  /** The raw path and query as sent, including `/services/api/v1`. */
  readonly target: string;
  readonly timestamp: string;
  readonly requestId: string;
  /** Lowercase hex SHA-256 of the body; the hash of "" when there is none. */
  readonly bodySha256: string;
  readonly keyId: string;
}

export function canonicalRequest(fields: SignedFields): string {
  return [
    SIGNATURE_DOMAIN,
    fields.method.toUpperCase(),
    fields.target,
    fields.timestamp,
    fields.requestId,
    fields.bodySha256,
    fields.keyId,
  ].join("\n");
}

export async function sha256HexBytes(data: Uint8Array<ArrayBuffer>): Promise<string> {
  const digest = new Uint8Array(await crypto.subtle.digest("SHA-256", data));
  return Array.from(digest, (byte) => byte.toString(16).padStart(2, "0")).join("");
}

/** `sha256:` and the lowercase hex SHA-256 of the raw public key. */
export async function keyFingerprint(publicKey: Uint8Array<ArrayBuffer>): Promise<string> {
  return `sha256:${await sha256HexBytes(publicKey)}`;
}

/** The signature from an `Authorization: Mattrax-Signature ml-dsa-65=<base64url>` header. */
export function parseAuthorization(header: string | undefined): Uint8Array<ArrayBuffer> | null {
  if (!header?.startsWith(AUTHORIZATION_PREFIX)) return null;
  const value = header.slice(AUTHORIZATION_PREFIX.length).trim();
  if (!/^[A-Za-z0-9_-]+$/.test(value)) return null;
  const bytes = base64UrlToBytes(value);
  return bytes?.length === ML_DSA_65_SIGNATURE_BYTES ? bytes : null;
}

export function authorizationHeader(signature: Uint8Array): string {
  return `${AUTHORIZATION_PREFIX}${bytesToBase64Url(signature)}`;
}

export function base64UrlToBytes(value: string): Uint8Array<ArrayBuffer> | null {
  try {
    const binary = atob(value.replaceAll('-', "+").replaceAll('_', "/"));
    return Uint8Array.from(binary, (char) => char.charCodeAt(0));
  } catch {
    return null;
  }
}

export function bytesToBase64Url(bytes: Uint8Array): string {
  let binary = "";
  for (const byte of bytes) binary += String.fromCharCode(byte);
  return btoa(binary).replaceAll('+', "-").replaceAll('/', "_").replace(/=+$/, "");
}

/** Verify a pure ML-DSA-65 signature (empty context) over `message`. False for a malformed key. */
export async function verifyMlDsa65(
  publicKey: Uint8Array<ArrayBuffer>,
  signature: Uint8Array<ArrayBuffer>,
  message: string,
): Promise<boolean> {
  if (publicKey.length !== ML_DSA_65_PUBLIC_KEY_BYTES) return false;
  try {
    // TypeScript's DOM types do not know WebCrypto's modern algorithms yet.
    const key = await crypto.subtle.importKey("raw-public" as "raw", publicKey, { name: "ML-DSA-65" }, false, ["verify"]);
    return await crypto.subtle.verify({ name: "ML-DSA-65" }, key, signature, new TextEncoder().encode(message));
  } catch {
    return false;
  }
}