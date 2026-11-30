import { headerValue } from "./clientAddress.js";
import type { HeaderSource } from "./clientAddress.js";

/**
 * Opt-in edge adapters.
 *
 * The hosted Worker trusts the Cloudflare mTLS handshake directly through
 * `request.cf`. A Node host behind CloudFront has no such object: CloudFront
 * terminates viewer TLS and forwards the verified certificate fields as
 * headers to the origin. Enabling this adapter is a deployment decision and
 * off by default, because those headers are caller-forgeable unless the
 * boundary also proves the request came through the configured distribution.
 */

/** A custom origin header CloudFront adds to every origin request. */
export const EDGE_ORIGIN_SECRET_HEADER = "x-mattrax-edge-secret";

/**
 * Internal marker the Node boundary adds after it has verified the origin
 * secret and translated the CloudFront fields. The boundary removes any
 * caller-supplied value first, so the marker never comes from the network.
 */
export const EDGE_VERIFIED_HEADER = "x-mattrax-edge-verified";
export const EDGE_VERIFIED_VALUE = "cloudfront";

export const CLOUDFRONT_VIEWER_ADDRESS_HEADER = "cloudfront-viewer-address";
export const CLOUDFRONT_VIEWER_CERT_PRESENT_HEADER = "cloudfront-viewer-cert-present";
export const CLOUDFRONT_VIEWER_CERT_SUBJECT_HEADER = "cloudfront-viewer-cert-subject";
export const CLOUDFRONT_VIEWER_CERT_SERIAL_HEADER = "cloudfront-viewer-cert-serial-number";
export const CLOUDFRONT_VIEWER_CERT_SHA256_HEADER = "cloudfront-viewer-cert-sha256";
export const CLOUDFRONT_VIEWER_CERT_PEM_HEADER = "cloudfront-viewer-cert-pem";

export type EdgeMode = "off" | "cloudfront";

export type EdgeConfig =
  | { readonly mode: "off" }
  | { readonly mode: "cloudfront"; readonly originSecret: string };

/** Minimum length for a shared origin secret; it is the only edge credential. */
export const EDGE_ORIGIN_SECRET_MIN_LENGTH = 32;

/**
 * `MATTRAX_EDGE` is intentionally a closed set. A typo must fail startup
 * rather than silently leave the origin trusting CloudFront-shaped headers.
 */
export const parseEdgeMode = (value: string | undefined): EdgeMode => {
  const mode = value?.trim().toLowerCase();

  if (mode === undefined || mode === "" || mode === "off") return "off";
  if (mode === "cloudfront") return "cloudfront";

  throw new Error('MATTRAX_EDGE must be "cloudfront" or unset');
};

export const parseEdgeOriginSecret = (value: string | undefined): string | undefined => {
  const secret = value?.trim();

  if (!secret) return undefined;
  if (secret.length < EDGE_ORIGIN_SECRET_MIN_LENGTH)
    throw new Error(
      `MATTRAX_EDGE_ORIGIN_SECRET must be at least ${EDGE_ORIGIN_SECRET_MIN_LENGTH} characters`,
    );

  return secret;
};

/** Validate a complete edge configuration before the host serves traffic. */
export const resolveEdgeConfig = (
  mode: string | undefined,
  originSecret: string | undefined,
): EdgeConfig => {
  const parsedMode = parseEdgeMode(mode);

  if (parsedMode === "off") return { mode: "off" };

  const secret = parseEdgeOriginSecret(originSecret);

  if (!secret)
    throw new Error("MATTRAX_EDGE_ORIGIN_SECRET is required when MATTRAX_EDGE=cloudfront");

  return { mode: "cloudfront", originSecret: secret };
};

/**
 * Compare without an early exit. The origin secret is a high-entropy value,
 * not a user password, but a timing side channel on it would still let an
 * attacker learn a valid secret one byte at a time.
 */
export const constantTimeEqual = (left: string, right: string): boolean => {
  const length = Math.max(left.length, right.length);
  let difference = left.length ^ right.length;

  for (let index = 0; index < length; index += 1)
    difference |= (left.charCodeAt(index) || 0) ^ (right.charCodeAt(index) || 0);

  return difference === 0;
};

export const edgeRequestIsTrusted = (headers: HeaderSource, originSecret: string): boolean => {
  const provided = headerValue(headers, EDGE_ORIGIN_SECRET_HEADER);

  return provided !== undefined && constantTimeEqual(provided, originSecret);
};
