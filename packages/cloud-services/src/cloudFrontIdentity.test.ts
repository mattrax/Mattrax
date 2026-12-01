import { describe, expect, it } from "vitest";
import { cloudFrontDeviceIdentity, pemToDerBase64 } from "./cloudFrontIdentity.js";

const derBase64 = "ZHVtbXktZGVy";
const pem = `-----BEGIN CERTIFICATE-----\n${derBase64}\n-----END CERTIFICATE-----`;
const encodedPem = encodeURIComponent(pem);

const headers = (record: Record<string, string>) => record;

const without = (record: Record<string, string>, name: string): Record<string, string> =>
  Object.fromEntries(Object.entries(record).filter(([key]) => key !== name));

const certificateHeaders = {
  "cloudfront-viewer-cert-present": "1",
  "cloudfront-viewer-cert-subject": "CN=device-dummy,OU=org-dummy,O=Acme",
  "cloudfront-viewer-cert-serial-number": "A1:B2:C3",
  "cloudfront-viewer-cert-sha256": "a".repeat(64),
  "cloudfront-viewer-cert-pem": encodedPem,
};

describe("CloudFront viewer certificate mapping", () => {
  it("maps subject, serial, SHA-256 and PEM to the internal identity bundle", () => {
    expect(cloudFrontDeviceIdentity(headers(certificateHeaders))).toEqual({
      certificate: "CN=device-dummy,OU=org-dummy,O=Acme",
      serial: "A1:B2:C3",
      fingerprint: "a".repeat(64),
      derBase64,
    });
  });

  it("accepts a Headers object as well as a plain record", () => {
    expect(cloudFrontDeviceIdentity(new Headers(certificateHeaders))).toMatchObject({
      certificate: "CN=device-dummy,OU=org-dummy,O=Acme",
      derBase64,
    });
  });

  it("URL-decodes the subject once, preserving a legitimate comma", () => {
    const identity = cloudFrontDeviceIdentity(
      headers({
        ...certificateHeaders,
        "cloudfront-viewer-cert-subject": encodeURIComponent("CN=device,ou=org + lab,OU=org-dummy"),
      }),
    );

    expect(identity?.certificate).toBe("CN=device,ou=org + lab,OU=org-dummy");
  });

  it("discards the whole bundle unless the present header is exactly 1", () => {
    for (const candidate of [
      without(certificateHeaders, "cloudfront-viewer-cert-present"),
      { ...certificateHeaders, "cloudfront-viewer-cert-present": "" },
      { ...certificateHeaders, "cloudfront-viewer-cert-present": "0" },
      { ...certificateHeaders, "cloudfront-viewer-cert-present": "true" },
    ])
      expect(cloudFrontDeviceIdentity(headers(candidate))).toBeUndefined();

    expect(
      cloudFrontDeviceIdentity(
        headers({ ...certificateHeaders, "cloudfront-viewer-cert-subject": "" }),
      ),
    ).toBeUndefined();
  });

  it("discards the bundle when the serial is missing", () => {
    expect(
      cloudFrontDeviceIdentity(
        headers(without(certificateHeaders, "cloudfront-viewer-cert-serial-number")),
      ),
    ).toBeUndefined();
  });

  it("normalises a hex fingerprint and drops a malformed one", () => {
    const spaced = "A".repeat(32) + ":" + "B".repeat(32);

    expect(
      cloudFrontDeviceIdentity(
        headers({ ...certificateHeaders, "cloudfront-viewer-cert-sha256": spaced }),
      )?.fingerprint,
    ).toBe("a".repeat(32) + "b".repeat(32));
    expect(
      cloudFrontDeviceIdentity(
        headers({ ...certificateHeaders, "cloudfront-viewer-cert-sha256": "not-a-fingerprint" }),
      )?.fingerprint,
    ).toBeUndefined();
  });

  it("omits DER when the PEM is absent, malformed or not a certificate", () => {
    expect(
      cloudFrontDeviceIdentity(headers(without(certificateHeaders, "cloudfront-viewer-cert-pem")))
        ?.derBase64,
    ).toBeUndefined();
    expect(pemToDerBase64("not a pem")).toBeUndefined();
    expect(pemToDerBase64("%E0%A4%A")).toBeUndefined();
    expect(
      pemToDerBase64(
        "%2D%2D%2D%2D%2DBEGIN%20CERTIFICATE%2D%2D%2D%2D%2D%0A%21%21%21%0A%2D%2D%2D%2D%2DEND%20CERTIFICATE%2D%2D%2D%2D%2D",
      ),
    ).toBeUndefined();
  });
});
