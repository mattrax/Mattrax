import type { IncomingHttpHeaders } from "node:http";
import {
  CLOUDFRONT_VIEWER_ADDRESS_HEADER,
  EDGE_VERIFIED_HEADER,
  EDGE_VERIFIED_VALUE,
  cloudFrontDeviceIdentity,
  cloudFrontViewerAddress,
  edgeRequestIsTrusted,
  headerValue,
} from "@mattrax/cloud-services";
import type { EdgeConfig } from "./config.js";

/**
 * Node boundary for the opt-in CloudFront adapter.
 *
 * CloudFront adds viewer-certificate and viewer-address headers to origin
 * requests, but so can any client that reaches the container directly. The
 * boundary therefore accepts those fields only when the request also carries
 * the configured origin secret. It then removes every caller-controlled
 * identity/forwarding header, translates the verified CloudFront fields into
 * the internal bundle, and marks the request for the shared API runtime.
 */

/** Railway's healthcheck must reach the container without the edge secret. */
export const EDGE_HEALTH_PATHS: ReadonlySet<string> = new Set(["/api/health", "/health"]);

export const isEdgeHealthPath = (pathname: string): boolean => EDGE_HEALTH_PATHS.has(pathname);

const remove = (headers: IncomingHttpHeaders, name: string): void => {
  delete headers[name];
};

/**
 * Remove everything a caller could use to impersonate a device or choose its
 * own rate-limit/audit address. Called before any mapping, so a forged header
 * cannot survive even if it shares a name with an internal field.
 */
const stripCallerControlledHeaders = (headers: IncomingHttpHeaders): void => {
  for (const name of Object.keys(headers)) {
    if (
      name.startsWith("x-device-identity-") ||
      name.startsWith("x-mattrax-") ||
      name.startsWith("x-forwarded-") ||
      name.startsWith("cloudfront-") ||
      name === "cf-connecting-ip" ||
      name === "x-real-ip" ||
      name === "forwarded"
    )
      remove(headers, name);
  }
};

/**
 * True when the request may proceed. When edge mode is disabled this always
 * succeeds and leaves the request untouched, preserving self-hosted and Worker
 * behaviour. In edge mode, a request without the origin secret is rejected
 * unless it is the health endpoint Railway polls directly.
 */
export const prepareEdgeRequest = (
  edge: EdgeConfig,
  headers: IncomingHttpHeaders,
  pathname: string,
): boolean => {
  if (edge.mode === "off") return true;
  if (isEdgeHealthPath(pathname)) {
    stripCallerControlledHeaders(headers);

    return true;
  }

  if (!edgeRequestIsTrusted(headers, edge.originSecret)) {
    // The caller is rejected, but leaving forged fields on the object makes a
    // future routing change dangerous. Remove them before returning the denial.
    stripCallerControlledHeaders(headers);

    return false;
  }

  const identity = cloudFrontDeviceIdentity(headers);
  const address = cloudFrontViewerAddress(headerValue(headers, CLOUDFRONT_VIEWER_ADDRESS_HEADER));

  stripCallerControlledHeaders(headers);

  if (identity) {
    headers["x-device-identity-certificate"] = identity.certificate;
    headers["x-device-identity-certificate-serial"] = identity.serial;
    if (identity.fingerprint)
      headers["x-device-identity-certificate-sha256"] = identity.fingerprint;
    if (identity.derBase64)
      headers["x-device-identity-certificate-der-base64"] = identity.derBase64;
  }

  if (address) headers["x-mattrax-client-address"] = address;
  headers[EDGE_VERIFIED_HEADER] = EDGE_VERIFIED_VALUE;

  return true;
};
