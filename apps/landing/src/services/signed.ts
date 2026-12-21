/**
 * Authenticating signed requests from Mattrax servers. The key ID header
 * says which key signed and what it may call: `tl_...` (a link's current
 * key) only `/tenants/me*`, and `sha256:<hex>` (a new key whose public key is
 * in the body) only link creation and re-keying.
 */
import { Effect } from "effect";
import { HttpServerRequest } from "effect/http";
import { resolveExpiredLink, setBillingHeader } from "./billing";
import {
  decodePublicKey,
  forbidden,
  invalidRequest,
  linkKeyReplaced,
  linkNotActive,
  linkNotFound,
  linkRevoked,
  nowSeconds,
  signatureInvalid,
} from "./common";
import { LinkStore } from "./link-store";
import { ServicesConfig } from "./platform";
import {
  canonicalRequest,
  HEADER_KEY_ID,
  HEADER_REQUEST_ID,
  HEADER_SERVER_VERSION,
  HEADER_TIMESTAMP,
  keyFingerprint,
  parseAuthorization,
  SIGNATURE_WINDOW_SECONDS,
  sha256HexBytes,
  verifyMlDsa65,
} from "./signing";

export interface SignedRequest {
  readonly keyId: string;
  readonly requestId: string;
  readonly bodySha256: string;
  readonly serverVersion: string | null;
  readonly canonical: string;
  readonly signature: Uint8Array<ArrayBuffer>;
}

/** Strip the scheme and host, keeping the path and query exactly as sent. */
const requestTarget = (url: string) => url.replace(/^[a-z][a-z0-9+.-]*:\/\/[^/?#]*/i, "") || "/";

/** Read the signing headers and body, and check the timestamp window. Does not verify the signature. */
const readSignedRequest = Effect.gen(function* () {
  const request = yield* HttpServerRequest.HttpServerRequest;
  const now = yield* nowSeconds;
  const keyId = request.headers[HEADER_KEY_ID];
  const requestId = request.headers[HEADER_REQUEST_ID];
  const timestamp = request.headers[HEADER_TIMESTAMP];
  const signature = parseAuthorization(request.headers.authorization);
  if (!keyId || !requestId || !timestamp || !signature) return yield* signatureInvalid();
  if (!/^[A-Za-z0-9_:-]{1,128}$/.test(keyId) || !/^[A-Za-z0-9_-]{1,128}$/.test(requestId) || !/^\d{1,12}$/.test(timestamp)) {
    return yield* signatureInvalid();
  }
  if (Math.abs(now - Number(timestamp)) > SIGNATURE_WINDOW_SECONDS) {
    return yield* signatureInvalid("The request timestamp is more than 5 minutes off. Check the server's clock.");
  }
  // Effect caches the body, so the payload decoder and the signature see the same bytes.
  const body = new Uint8Array(
    yield* request.arrayBuffer.pipe(Effect.mapError(() => invalidRequest("Could not read the request body."))),
  );
  const bodySha256 = yield* Effect.promise(() => sha256HexBytes(body));
  const version = request.headers[HEADER_SERVER_VERSION]?.trim();
  return {
    keyId,
    requestId,
    bodySha256,
    serverVersion: version && version.length <= 64 ? version : null,
    signature,
    canonical: canonicalRequest({
      method: request.method,
      target: requestTarget(request.originalUrl),
      timestamp,
      requestId,
      bodySha256,
      keyId,
    }),
  } satisfies SignedRequest;
});

const verify = (publicKey: Uint8Array<ArrayBuffer>, signed: SignedRequest) =>
  Effect.promise(() => verifyMlDsa65(publicKey, signed.signature, signed.canonical));

/**
 * For `POST /tenant-links` and re-keying: the request must be signed by the
 * key in the body, named by its fingerprint. The fingerprint is checked
 * before the (slower) signature.
 */
export const authenticateNewKey = Effect.fn("signed.authenticateNewKey")(function* (publicKey: Uint8Array<ArrayBuffer>) {
  const signed = yield* readSignedRequest;
  if (!signed.keyId.startsWith("sha256:")) return yield* forbidden("This endpoint must be signed by the new key.");
  if (signed.keyId !== (yield* Effect.promise(() => keyFingerprint(publicKey)))) {
    return yield* signatureInvalid("The key ID is not the fingerprint of the public key in the body.");
  }
  if (!(yield* verify(publicKey, signed))) return yield* signatureInvalid();
  return signed;
});

function platformPublicKey(json: string, keyId: string): Uint8Array<ArrayBuffer> | null {
  let parsed: unknown;
  try {
    parsed = JSON.parse(json) as unknown;
  } catch {
    return null;
  }
  if (typeof parsed !== "object" || parsed === null || Array.isArray(parsed)) return null;
  const encoded = (parsed as Record<string, string>)[keyId];
  return typeof encoded === "string" ? decodePublicKey(encoded) : null;
}

/**
 * For `/internal/cloud/*`: the request must be signed by one of the configured
 * platform keys. Tenant and new-key IDs are forbidden here.
 */
export const authenticatePlatform = Effect.fn("signed.authenticatePlatform")(function* () {
  const signed = yield* readSignedRequest;
  if (!signed.keyId.startsWith("platform:")) return yield* forbidden("This key cannot call Cloud endpoints.");
  const config = yield* ServicesConfig;
  const publicKey = platformPublicKey(config.platformKeys, signed.keyId);
  if (!publicKey) return yield* forbidden("This Cloud platform key is not configured.");
  if (!(yield* verify(publicKey, signed))) return yield* signatureInvalid();
  return signed;
});

/**
 * For `/tenants/me*`: the request must be signed by the link's current key,
 * and the link must be active. A pending link only learns that it is not
 * active yet. The previous key is only used to answer `link_key_replaced`.
 */
export const authenticateLink = Effect.gen(function* () {
  const links = yield* LinkStore;
  const signed = yield* readSignedRequest;
  if (!/^tl_[A-Za-z0-9_-]{16,64}$/.test(signed.keyId)) {
    if (signed.keyId.startsWith("sha256:") || signed.keyId.startsWith("platform:")) {
      return yield* forbidden("This key cannot call tenant endpoints.");
    }
    return yield* signatureInvalid();
  }
  let link = yield* links.get(signed.keyId);
  if (!link) return yield* linkNotFound();
  if (!(yield* verify(link.publicKey, signed))) {
    if (link.previousPublicKey && (yield* verify(link.previousPublicKey, signed))) return yield* linkKeyReplaced();
    return yield* signatureInvalid();
  }
  yield* setBillingHeader(link);
  if (link.status === "revoked") return yield* linkRevoked();
  if (link.status === "pending") {
    if ((link.expiresAt ?? 0) > (yield* nowSeconds)) return yield* linkNotActive();
    // A completed Checkout session activates its link even after the link expired.
    const activated = yield* resolveExpiredLink(link);
    if (!activated) return yield* linkNotFound();
    link = activated;
    yield* setBillingHeader(link);
  }
  if (signed.serverVersion) yield* links.setServerVersion(link.id, signed.serverVersion);
  return { link, signed };
});