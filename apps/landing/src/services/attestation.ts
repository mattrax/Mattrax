import { Effect } from "effect";
import { decodeBase64 } from "./common";
import { base64UrlToBytes, verifyMlDsa65 } from "./signing";
import type { PlatformKey } from "./platform";

export const ATTESTATION_DOMAIN = "MATTRAX-PLATFORM-ATTEST-V1";

export const attestationMessage = (fields: { readonly code: string; readonly origin: string; readonly tenantId: string; readonly publicKey: string }) =>
  [ATTESTATION_DOMAIN, fields.code, fields.origin, fields.tenantId, fields.publicKey].join("\n");

/** A platform origin's links carry an ML-DSA-65 attestation over every completion field. */
export const checkPlatformAttestation = (
  key: PlatformKey,
  attestation: { readonly key_id: string; readonly signature: string } | undefined,
  fields: { readonly code: string; readonly origin: string; readonly tenantId: string; readonly publicKey: string },
) =>
  Effect.promise(async () => {
    if (!attestation || attestation.key_id !== key.keyId) return false;
    const publicKey = decodeBase64(key.publicKey);
    const signature = base64UrlToBytes(attestation.signature);
    if (!publicKey || !signature) return false;
    return verifyMlDsa65(publicKey, signature, attestationMessage(fields));
  });
