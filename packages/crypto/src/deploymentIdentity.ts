import { CryptoError } from "./crypto.ts";

/**
 * Ed25519 deployment identity.
 *
 * A self-hosted deployment identifies itself to the Mattrax services with a
 * key pair created on first boot. The private key never leaves the deployment:
 * it is sealed with `AUTH_SECRET` in MySQL and only used locally to sign a
 * bounded canonical request. The public key is registered with services and
 * its SHA-256 fingerprint is the stable deployment id used by analytics.
 *
 * The wire format is deliberately small:
 * - public key: base64url of the 32-byte raw Ed25519 public key;
 * - private key: base64url of the PKCS#8 DER, sealed at rest;
 * - fingerprint: `sha256:<64 lowercase hex>` over the raw public key;
 * - deployment id: `dp_<fingerprint hex>`.
 */

const encoder = new TextEncoder();

/** Ed25519 keys are 32 bytes in their raw public form. */
const ED25519_PUBLIC_KEY_BYTES = 32;

/**
 * Version prefix for the canonical request. Changing the signed fields must
 * bump this so an old verifier cannot accept a new request by accident.
 */
export const DEPLOYMENT_REQUEST_VERSION = "mattrax-deployment.v1";

/** Header names carrying a signed deployment request. */
export const DEPLOYMENT_IDENTITY_HEADERS = {
  fingerprint: "x-mattrax-deployment-fingerprint",
  timestamp: "x-mattrax-deployment-timestamp",
  signature: "x-mattrax-deployment-signature",
} as const;

/** Accept a signed request within this window on either side of the clock. */
export const DEPLOYMENT_REQUEST_MAX_SKEW_SECONDS = 300;

export type DeploymentRequest = {
  readonly method: string;
  readonly path: string;
  /** Unix seconds as a string, exactly as sent in the header. */
  readonly timestamp: string;
  /** Exact request body bytes as UTF-8. */
  readonly body: string;
};

export type DeploymentRequestSignature = {
  readonly fingerprint: string;
  readonly timestamp: string;
  readonly signature: string;
};

const bytesToBase64Url = (bytes: Uint8Array): string => {
  let binary = "";

  for (let index = 0; index < bytes.byteLength; index++)
    binary += String.fromCharCode(bytes[index]);

  return btoa(binary).replaceAll("+", "-").replaceAll("/", "_").replace(/=+$/, "");
};

const base64UrlToBytes = (value: string): Uint8Array => {
  if (!/^[A-Za-z0-9_-]*$/.test(value)) throw new Error("Value is not base64url");

  const padded = value
    .replaceAll("-", "+")
    .replaceAll("_", "/")
    .padEnd(Math.ceil(value.length / 4) * 4, "=");
  const binary = atob(padded);
  const bytes = new Uint8Array(binary.length);

  for (let index = 0; index < binary.length; index++) bytes[index] = binary.charCodeAt(index);

  return bytes;
};

const toArrayBuffer = (bytes: Uint8Array): ArrayBuffer => {
  const buffer = new ArrayBuffer(bytes.byteLength);

  new Uint8Array(buffer).set(bytes);

  return buffer;
};

const sha256 = async (data: Uint8Array): Promise<Uint8Array> =>
  new Uint8Array(await crypto.subtle.digest("SHA-256", toArrayBuffer(data)));

/** Generate an extractable Ed25519 key pair for a deployment. */
export async function generateDeploymentKeyPair(): Promise<CryptoKeyPair> {
  return crypto.subtle.generateKey({ name: "Ed25519" }, true, ["sign", "verify"]);
}

/** Export the raw public key as base64url. */
export async function exportDeploymentPublicKey(key: CryptoKey): Promise<string> {
  const raw = new Uint8Array(await crypto.subtle.exportKey("raw", key));

  if (raw.byteLength !== ED25519_PUBLIC_KEY_BYTES)
    throw new Error("The deployment public key is not Ed25519");

  return bytesToBase64Url(raw);
}

/** Export the PKCS#8 private key as base64url. Seal it before storing. */
export async function exportDeploymentPrivateKey(key: CryptoKey): Promise<string> {
  return bytesToBase64Url(new Uint8Array(await crypto.subtle.exportKey("pkcs8", key)));
}

/** Import a base64url raw Ed25519 public key for verification. */
export async function importDeploymentPublicKey(publicKey: string): Promise<CryptoKey> {
  const bytes = base64UrlToBytes(publicKey);

  if (bytes.byteLength !== ED25519_PUBLIC_KEY_BYTES)
    throw new Error("The deployment public key is not Ed25519");

  return crypto.subtle.importKey("raw", toArrayBuffer(bytes), { name: "Ed25519" }, true, [
    "verify",
  ]);
}

/** Import a base64url PKCS#8 Ed25519 private key for signing. */
export async function importDeploymentPrivateKey(privateKey: string): Promise<CryptoKey> {
  return crypto.subtle.importKey(
    "pkcs8",
    toArrayBuffer(base64UrlToBytes(privateKey)),
    { name: "Ed25519" },
    true,
    ["sign"],
  );
}

/**
 * The stable public fingerprint of a deployment key.
 *
 * It hashes the raw public key rather than the PKCS#8/SPKI envelope so the
 * same key has the same fingerprint regardless of how it was exported. The
 * result is safe to publish: it is a one-way digest of public material.
 */
export async function deploymentKeyFingerprint(publicKey: string): Promise<string> {
  const bytes = base64UrlToBytes(publicKey);

  if (bytes.byteLength !== ED25519_PUBLIC_KEY_BYTES)
    throw new Error("The deployment public key is not Ed25519");

  const digest = await sha256(bytes);

  return `sha256:${Array.from(digest, (byte) => byte.toString(16).padStart(2, "0")).join("")}`;
}

/** A stable analytics/usage id derived from the public fingerprint. */
export const deploymentIdFromFingerprint = (fingerprint: string): string =>
  `dp_${fingerprint.replace(/^sha256:/, "")}`;

/** True when the value is a fingerprint this module would produce. */
export const isDeploymentKeyFingerprint = (value: string): boolean =>
  /^sha256:[0-9a-f]{64}$/.test(value);

/** True when the value is a base64url Ed25519 public key. */
export const isDeploymentPublicKey = (value: string): boolean => {
  try {
    return base64UrlToBytes(value).byteLength === ED25519_PUBLIC_KEY_BYTES;
  } catch {
    return false;
  }
};

/**
 * Canonical bytes signed by a deployment request.
 *
 * The body digest binds the exact JSON that was sent. `path` is the request
 * path only (no query) because licence calls do not put data in the query
 * string and a canonical form cannot accidentally include a token.
 */
export const deploymentRequestMessage = async (input: DeploymentRequest): Promise<string> => {
  const bodyDigest = bytesToBase64Url(await sha256(encoder.encode(input.body)));

  return [
    DEPLOYMENT_REQUEST_VERSION,
    input.method.toUpperCase(),
    input.path,
    input.timestamp,
    bodyDigest,
  ].join("\n");
};

/** Sign one canonical deployment request with an already imported key. */
export async function signDeploymentRequestWithKey(
  key: CryptoKey,
  input: DeploymentRequest,
): Promise<string> {
  const message = await deploymentRequestMessage(input);

  return bytesToBase64Url(
    new Uint8Array(await crypto.subtle.sign({ name: "Ed25519" }, key, encoder.encode(message))),
  );
}

/** Sign one canonical deployment request. Returns base64url. */
export async function signDeploymentRequest(
  privateKey: string,
  input: DeploymentRequest,
): Promise<string> {
  return signDeploymentRequestWithKey(await importDeploymentPrivateKey(privateKey), input);
}

/** Verify one canonical deployment request signature. Never throws for a bad signature. */
export async function verifyDeploymentRequest(
  publicKey: string,
  input: DeploymentRequest,
  signature: string,
): Promise<boolean> {
  try {
    const key = await importDeploymentPublicKey(publicKey);
    const message = await deploymentRequestMessage(input);

    return await crypto.subtle.verify(
      { name: "Ed25519" },
      key,
      toArrayBuffer(base64UrlToBytes(signature)),
      encoder.encode(message),
    );
  } catch {
    return false;
  }
}

/**
 * Whether a signed request timestamp is inside the accepted clock window.
 * Malformed values are rejected rather than coerced.
 */
export const deploymentRequestTimestampFresh = (
  timestamp: string,
  now: number = Date.now(),
): boolean => {
  if (!/^\d{1,12}$/.test(timestamp)) return false;

  const seconds = Number(timestamp);

  if (!Number.isFinite(seconds)) return false;
  const skew = Math.abs(now / 1_000 - seconds);

  return skew <= DEPLOYMENT_REQUEST_MAX_SKEW_SECONDS;
};

/** Build the three headers for a signed request. */
export const deploymentRequestHeaders = (
  fingerprint: string,
  timestamp: string,
  signature: string,
) => ({
  [DEPLOYMENT_IDENTITY_HEADERS.fingerprint]: fingerprint,
  [DEPLOYMENT_IDENTITY_HEADERS.timestamp]: timestamp,
  [DEPLOYMENT_IDENTITY_HEADERS.signature]: signature,
});

/** A typed error for identity operations that must not leak key material. */
export const deploymentIdentityError = (message: string, cause?: unknown): CryptoError =>
  new CryptoError({ message, ...(cause === undefined ? {} : { cause }) });
