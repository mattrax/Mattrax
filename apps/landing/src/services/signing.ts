export const ML_DSA_65_PUBLIC_KEY_BYTES = 1952;
export const ML_DSA_65_SIGNATURE_BYTES = 3309;
export const CONNECT_NONCE_BYTES = 32;
export const KEY_ID_HEADER = "x-mattrax-key-id";

const CONNECT_DOMAIN = new TextEncoder().encode("mattrax services connect\n");

export function connectMessage(nonce: Uint8Array): Uint8Array<ArrayBuffer> {
  const message = new Uint8Array(CONNECT_DOMAIN.length + nonce.length);
  message.set(CONNECT_DOMAIN, 0);
  message.set(nonce, CONNECT_DOMAIN.length);
  return message;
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
