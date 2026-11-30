import { headerValue } from "./clientAddress.js";
import type { HeaderSource } from "./clientAddress.js";
import {
  CLOUDFRONT_VIEWER_CERT_PEM_HEADER,
  CLOUDFRONT_VIEWER_CERT_PRESENT_HEADER,
  CLOUDFRONT_VIEWER_CERT_SERIAL_HEADER,
  CLOUDFRONT_VIEWER_CERT_SHA256_HEADER,
  CLOUDFRONT_VIEWER_CERT_SUBJECT_HEADER,
} from "./edge.js";

export type CloudFrontDeviceIdentity = {
  readonly certificate: string;
  readonly serial: string;
  readonly fingerprint?: string;
  readonly derBase64?: string;
};

/** CloudFront headers are URL-encoded when their value contains separators. */
export const decodeCloudFrontHeader = (value: string): string => {
  try {
    return decodeURIComponent(value);
  } catch {
    return value;
  }
};

/**
 * CloudFront sends the leaf as `-----BEGIN CERTIFICATE-----%0A...`. The
 * Windows WSTEP backend wants the same certificate as plain base64 DER, so
 * remove the PEM envelope and line breaks instead of decoding/re-encoding the
 * bytes. Anything that is not a single well-formed certificate is discarded.
 */
export const pemToDerBase64 = (value: string): string | undefined => {
  const pem = decodeCloudFrontHeader(value).trim();
  const match = /-----BEGIN CERTIFICATE-----([\s\S]*?)-----END CERTIFICATE-----/.exec(pem);

  if (!match) return undefined;

  const encoded = match[1].replaceAll(/\s+/g, "");

  return encoded.length > 0 && /^[A-Za-z0-9+/]+={0,2}$/.test(encoded) ? encoded : undefined;
};

const validFingerprint = (value: string | undefined): string | undefined => {
  const fingerprint = value?.replaceAll(/[^0-9a-f]/gi, "").toLowerCase();

  return fingerprint?.length === 64 ? fingerprint : undefined;
};

/**
 * Translate CloudFront's verified viewer-certificate headers into the internal
 * identity bundle. The caller must already have proved the request came through
 * the configured distribution; this function only parses.
 *
 * A certificate is all-or-nothing on the fields CloudFront supplies: a missing
 * subject or serial discards the bundle. The runtime additionally requires a
 * CN before it forwards the identity to a handler, so a partial header set
 * cannot route a Windows request by OU while omitting the device identity.
 */
export const cloudFrontDeviceIdentity = (
  headers: HeaderSource,
): CloudFrontDeviceIdentity | undefined => {
  // CloudFront sets this to "1" only when the viewer presented a certificate.
  // Require the positive signal: a missing header is a protocol/configuration
  // failure, not an implicit certificate.
  if (headerValue(headers, CLOUDFRONT_VIEWER_CERT_PRESENT_HEADER) !== "1") return undefined;

  const subject = headerValue(headers, CLOUDFRONT_VIEWER_CERT_SUBJECT_HEADER);
  const serial = headerValue(headers, CLOUDFRONT_VIEWER_CERT_SERIAL_HEADER);

  if (!subject || !serial) return undefined;

  const certificate = decodeCloudFrontHeader(subject).trim();

  if (!certificate) return undefined;

  const pem = headerValue(headers, CLOUDFRONT_VIEWER_CERT_PEM_HEADER);

  return {
    certificate,
    serial,
    fingerprint: validFingerprint(headerValue(headers, CLOUDFRONT_VIEWER_CERT_SHA256_HEADER)),
    derBase64: pem ? pemToDerBase64(pem) : undefined,
  };
};
