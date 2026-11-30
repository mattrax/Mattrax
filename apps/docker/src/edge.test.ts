import type { IncomingHttpHeaders } from "node:http";
import { describe, expect, it } from "vitest";
import {
  EDGE_ORIGIN_SECRET_HEADER,
  EDGE_VERIFIED_HEADER,
  EDGE_VERIFIED_VALUE,
} from "@mattrax/cloud-services";
import type { EdgeConfig } from "./config.js";
import { prepareEdgeRequest } from "./edge.js";

const originSecret = "edge-secret-0123456789abcdef0123456789abcdef";
const cloudfront: EdgeConfig = { mode: "cloudfront", originSecret };
const off: EdgeConfig = { mode: "off" };
const derBase64 = "ZHVtbXktZGVy";
const pem = encodeURIComponent(
  `-----BEGIN CERTIFICATE-----\n${derBase64}\n-----END CERTIFICATE-----`,
);

const trustedHeaders = (overrides: IncomingHttpHeaders = {}): IncomingHttpHeaders => ({
  [EDGE_ORIGIN_SECRET_HEADER]: originSecret,
  "cloudfront-viewer-address": "203.0.113.42:51515",
  "cloudfront-viewer-cert-present": "1",
  "cloudfront-viewer-cert-subject": "CN=device-dummy,OU=org-dummy",
  "cloudfront-viewer-cert-serial-number": "A1:B2:C3",
  "cloudfront-viewer-cert-sha256": "a".repeat(64),
  "cloudfront-viewer-cert-pem": pem,
  "x-device-identity-certificate": "CN=forged,OU=org-dummy",
  "x-device-identity-certificate-serial": "FF:FF",
  "x-mattrax-client-address": "198.51.100.9",
  "x-mattrax-edge-verified": "forged",
  "x-mattrax-peer-address": "10.0.0.2",
  "x-forwarded-for": "198.51.100.9",
  "x-real-ip": "198.51.100.9",
  "cf-connecting-ip": "198.51.100.9",
  ...overrides,
});

describe("CloudFront Node boundary", () => {
  it("leaves requests untouched when edge mode is off", () => {
    const headers = trustedHeaders();

    expect(prepareEdgeRequest(off, headers, "GET", "/api/v1/me")).toBe(true);
    expect(headers["x-device-identity-certificate"]).toBe("CN=forged,OU=org-dummy");
    expect(headers[EDGE_ORIGIN_SECRET_HEADER]).toBe(originSecret);
  });

  it("rejects a request without the origin secret and never forwards forged fields", () => {
    const headers = trustedHeaders({ [EDGE_ORIGIN_SECRET_HEADER]: undefined });

    expect(prepareEdgeRequest(cloudfront, headers, "GET", "/api/v1/me")).toBe(false);
    expect(headers["x-device-identity-certificate"]).toBeUndefined();
    expect(headers["cloudfront-viewer-cert-subject"]).toBeUndefined();
    expect(headers["x-forwarded-for"]).toBeUndefined();
  });

  it("rejects the wrong origin secret", () => {
    expect(
      prepareEdgeRequest(
        cloudfront,
        trustedHeaders({ [EDGE_ORIGIN_SECRET_HEADER]: "wrong-secret" }),
        "POST",
        "/mdm/windows/management",
      ),
    ).toBe(false);
  });

  it("allows only GET/HEAD /api/health without the edge secret", () => {
    for (const method of ["GET", "HEAD"]) {
      const headers = trustedHeaders({ [EDGE_ORIGIN_SECRET_HEADER]: undefined });

      expect(prepareEdgeRequest(cloudfront, headers, method, "/api/health")).toBe(true);
      expect(headers["x-device-identity-certificate"]).toBeUndefined();
      expect(headers["cloudfront-viewer-cert-subject"]).toBeUndefined();
    }

    expect(prepareEdgeRequest(cloudfront, {}, "GET", "/health")).toBe(false);
    expect(prepareEdgeRequest(cloudfront, {}, "POST", "/api/health")).toBe(false);
    expect(prepareEdgeRequest(cloudfront, {}, "GET", "/api/ready")).toBe(false);
  });

  it("rebuilds identity and address from the verified CloudFront fields only", () => {
    const headers = trustedHeaders();

    expect(prepareEdgeRequest(cloudfront, headers, "POST", "/mdm/apple/mdm")).toBe(true);
    expect(headers["x-device-identity-certificate"]).toBe("CN=device-dummy,OU=org-dummy");
    expect(headers["x-device-identity-certificate-serial"]).toBe("A1:B2:C3");
    expect(headers["x-device-identity-certificate-sha256"]).toBe("a".repeat(64));
    expect(headers["x-device-identity-certificate-der-base64"]).toBe(derBase64);
    expect(headers["x-mattrax-client-address"]).toBe("203.0.113.42");
    expect(headers[EDGE_VERIFIED_HEADER]).toBe(EDGE_VERIFIED_VALUE);

    for (const name of [
      EDGE_ORIGIN_SECRET_HEADER,
      "cloudfront-viewer-address",
      "cloudfront-viewer-cert-subject",
      "x-forwarded-for",
      "x-real-ip",
      "cf-connecting-ip",
      "x-mattrax-peer-address",
    ])
      expect(headers[name]).toBeUndefined();
    expect(Object.keys(headers).some((name) => name.startsWith("cloudfront-"))).toBe(false);
    expect(Object.keys(headers).some((name) => name.startsWith("x-forwarded-"))).toBe(false);
  });

  it("keeps bracketed and unbracketed IPv6 viewer addresses and strips the port", () => {
    for (const [viewerAddress, expected] of [
      ["[2001:db8:85a3::8a2e:370:7334]:443", "2001:db8:85a3::8a2e:370:7334"],
      ["2001:db8:85a3::8a2e:370:7334:4444", "2001:db8:85a3::8a2e:370:7334"],
      ["2001:db8:85a3::8a2e:370:7334:44444", "2001:db8:85a3::8a2e:370:7334"],
    ] as const) {
      const headers = trustedHeaders({ "cloudfront-viewer-address": viewerAddress });

      expect(prepareEdgeRequest(cloudfront, headers, "POST", "/mdm/apple/mdm")).toBe(true);
      expect(headers["x-mattrax-client-address"]).toBe(expected);
    }
  });

  it("still marks a browser request with no client certificate", () => {
    const headers = trustedHeaders({
      "cloudfront-viewer-cert-present": "0",
      "cloudfront-viewer-cert-subject": undefined,
      "cloudfront-viewer-cert-serial-number": undefined,
    });

    expect(prepareEdgeRequest(cloudfront, headers, "GET", "/api/v1/me")).toBe(true);
    expect(headers["x-device-identity-certificate"]).toBeUndefined();
    expect(headers["x-device-identity-certificate-serial"]).toBeUndefined();
    expect(headers[EDGE_VERIFIED_HEADER]).toBe(EDGE_VERIFIED_VALUE);
    expect(headers["x-mattrax-client-address"]).toBe("203.0.113.42");
  });

  it("drops a malformed CloudFront certificate without keeping caller identity", () => {
    const headers = trustedHeaders({ "cloudfront-viewer-cert-subject": "" });

    expect(prepareEdgeRequest(cloudfront, headers, "POST", "/mdm/windows/management")).toBe(true);
    expect(headers["x-device-identity-certificate"]).toBeUndefined();
    expect(headers["x-device-identity-certificate-serial"]).toBeUndefined();
  });
});
