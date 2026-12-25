export const ML_DSA_65_PUBLIC_KEY_BYTES = 1952;
export const ML_DSA_65_SIGNATURE_BYTES = 3309;
export const CONNECT_NONCE_BYTES = 32;
export const CONNECT_SKEW_SECONDS = 300;
export const KEY_HEADER = "x-mattrax-key";
export const TIMESTAMP_HEADER = "x-mattrax-timestamp";
export const NONCE_HEADER = "x-mattrax-nonce";
export const SIGNATURE_HEADER = "x-mattrax-signature";

export function connectMessage(audience: string, timestamp: number, nonce: string): Uint8Array<ArrayBuffer> {
  return new TextEncoder().encode(`mattrax services connect\n${audience}\n${timestamp}\n${nonce}`);
}

export async function sha256HexBytes(data: Uint8Array<ArrayBuffer>): Promise<string> {
  const digest = new Uint8Array(await crypto.subtle.digest("SHA-256", data));
  return Array.from(digest, (byte) => byte.toString(16).padStart(2, "0")).join("");
}

export async function keyFingerprint(publicKey: Uint8Array<ArrayBuffer>): Promise<string> {
  return `sha256:${await sha256HexBytes(publicKey)}`;
}

export function isKeyId(value: string): boolean {
  return /^sha256:[0-9a-f]{64}$/.test(value);
}

export async function verifyMlDsa65(
  publicKey: Uint8Array<ArrayBuffer>,
  signature: Uint8Array<ArrayBuffer>,
  message: Uint8Array<ArrayBuffer>,
): Promise<boolean> {
  if (publicKey.length !== ML_DSA_65_PUBLIC_KEY_BYTES || signature.length !== ML_DSA_65_SIGNATURE_BYTES) return false;
  try {
    const key = await crypto.subtle.importKey("raw-public" as "raw", publicKey, { name: "ML-DSA-65" }, false, ["verify"]);
    return await crypto.subtle.verify({ name: "ML-DSA-65" }, key, signature, message);
  } catch {
    return false;
  }
}

const decodeBase64 = (value: string): Uint8Array<ArrayBuffer> | null => {
  try {
    return Uint8Array.from(atob(value), (char) => char.charCodeAt(0));
  } catch {
    return null;
  }
};

export interface Connect {
  readonly keyId: string;
  readonly timestamp: number;
  readonly nonce: string;
}

/** The key ID an upgrade claims, before its signature is checked. */
export async function claimedKeyId(headers: Headers): Promise<string | null> {
  const publicKey = decodeBase64(headers.get(KEY_HEADER) ?? "");
  return publicKey?.length === ML_DSA_65_PUBLIC_KEY_BYTES ? keyFingerprint(publicKey) : null;
}

/** The key an upgrade proves: signed for `audience` within the allowed skew of `now`. */
export async function verifyConnect(headers: Headers, audience: string, now: number): Promise<Connect | null> {
  const publicKey = decodeBase64(headers.get(KEY_HEADER) ?? "");
  const signature = decodeBase64(headers.get(SIGNATURE_HEADER) ?? "");
  const nonce = headers.get(NONCE_HEADER) ?? "";
  const stamp = headers.get(TIMESTAMP_HEADER) ?? "";
  const timestamp = /^-?\d{1,15}$/.test(stamp) ? Number(stamp) : null;
  if (!publicKey || !signature || timestamp === null || decodeBase64(nonce)?.length !== CONNECT_NONCE_BYTES) return null;
  if (Math.abs(now - timestamp) > CONNECT_SKEW_SECONDS) return null;
  if (!(await verifyMlDsa65(publicKey, signature, connectMessage(audience, timestamp, nonce)))) return null;
  return { keyId: await keyFingerprint(publicKey), timestamp, nonce };
}
