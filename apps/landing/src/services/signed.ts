/**
 * Authenticating signed requests from Mattrax servers. `tl_...` names a
 * link's key; `sha256:<hex>` names a new key whose public key is in the body.
 */
import { Effect } from "effect";
import { HttpServerRequest } from "effect/http";
import { forbidden, invalidRequest, nowSeconds } from "./common";
import { LinkStore } from "./link-store";
import type { TenantLink } from "./link-store";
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
import { Unauthorized } from "./api";

export interface SignedRequest {
  readonly keyId: string;
  readonly requestId: string;
  readonly bodySha256: string;
  readonly serverVersion: string | null;
  readonly canonical: string;
  readonly signature: Uint8Array<ArrayBuffer>;
}

const requestTarget = (url: string) => url.replace(/^[a-z][a-z0-9+.-]*:\/\/[^/?#]*/i, "") || "/";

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
  const body = new Uint8Array(yield* request.arrayBuffer.pipe(Effect.mapError(() => invalidRequest("Could not read the request body."))));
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

export const signatureInvalid = (message = "The request signature is missing or invalid.") =>
  new Unauthorized({ code: "signature_invalid", message });

/** The body's key must be the one named by the signature's fingerprint. */
export const authenticateNewKey = (publicKey: Uint8Array<ArrayBuffer>) =>
  Effect.gen(function* () {
    const signed = yield* readSignedRequest;
    if (!signed.keyId.startsWith("sha256:")) return yield* Effect.fail(forbidden("This endpoint must be signed by the new key."));
    if (signed.keyId !== (yield* Effect.promise(() => keyFingerprint(publicKey)))) {
      return yield* Effect.fail(signatureInvalid("The key ID is not the fingerprint of the public key in the body."));
    }
    if (!(yield* verify(publicKey, signed))) return yield* Effect.fail(signatureInvalid());
    return signed;
  });

/** The request must be signed by the link's key. Revoked links are returned, so the caller decides. */
export const authenticateLink = Effect.gen(function* () {
  const links = yield* LinkStore;
  const signed = yield* readSignedRequest;
  if (!/^tl_[A-Za-z0-9_-]{16,64}$/.test(signed.keyId)) {
    return yield* Effect.fail(forbidden("This key cannot call tenant endpoints."));
  }
  const link = yield* links.linkById(signed.keyId);
  if (!link) return yield* Effect.fail(forbidden("This link does not exist."));
  if (!(yield* verify(link.publicKey, signed))) return yield* Effect.fail(signatureInvalid());
  return { link: link as TenantLink, signed };
});

