import { describe, expect, it } from "vitest";
import {
  boundedClientAddress,
  clientAddress,
  cloudFrontViewerAddress,
  isValidClientAddress,
} from "./clientAddress.js";

const headers = (record: Record<string, string>) => record;

describe("trusted client address", () => {
  it("uses Cloudflare's edge header when the request came through Cloudflare", () => {
    expect(
      clientAddress(
        headers({
          "cf-connecting-ip": "203.0.113.4",
          "x-forwarded-for": "198.51.100.9",
        }),
        { cloudflare: true, trustForwarded: false },
      ),
    ).toBe("203.0.113.4");
  });

  it("never trusts a caller-supplied forwarded chain by default", () => {
    expect(
      clientAddress(headers({ "x-forwarded-for": "203.0.113.4" }), { trustForwarded: false }),
    ).toBeNull();
    expect(clientAddress(headers({ "x-real-ip": "203.0.113.4" }))).toBeNull();
  });

  it("uses the last forwarded hop, not the caller-chosen first hop", () => {
    expect(
      clientAddress(headers({ "x-forwarded-for": "198.51.100.9, 10.0.0.1, 203.0.113.4" }), {
        trustForwarded: true,
      }),
    ).toBe("203.0.113.4");
  });

  it("falls back to x-real-ip behind a trusted proxy", () => {
    expect(clientAddress(headers({ "x-real-ip": "203.0.113.7" }), { trustForwarded: true })).toBe(
      "203.0.113.7",
    );
  });

  it("keeps a valid IPv6 address and rejects a header that is not an IP", () => {
    const ipv6 = "2001:db8:85a3::8a2e:370:7334";

    expect(boundedClientAddress(headers({ "cf-connecting-ip": ipv6 }), { cloudflare: true })).toBe(
      ipv6,
    );
    expect(
      clientAddress(headers({ "cf-connecting-ip": "not-an-ip" }), { cloudflare: true }),
    ).toBeNull();
    expect(
      clientAddress(headers({ "x-forwarded-for": "203.0.113.4, junk" }), {
        trustForwarded: true,
      }),
    ).toBeNull();
  });

  it("reads Headers as well as a plain record", () => {
    const requestHeaders = new Headers({ "cf-connecting-ip": "203.0.113.5" });

    expect(clientAddress(requestHeaders, { cloudflare: true })).toBe("203.0.113.5");
  });
});

describe("CloudFront viewer address", () => {
  it("extracts an IPv4 address from CloudFront's address:port value", () => {
    expect(cloudFrontViewerAddress("203.0.113.42:51515")).toBe("203.0.113.42");
    expect(cloudFrontViewerAddress("203.0.113.42")).toBe("203.0.113.42");
  });

  it("extracts the address from CloudFront's bracketed and bare forms", () => {
    for (const [value, expected] of [
      ["[2001:db8:85a3::8a2e:370:7334]:443", "2001:db8:85a3::8a2e:370:7334"],
      ["[::1]:443", "::1"],
      // A bare address is only unambiguous when its final hextet is not a
      // possible port; CloudFront's real IPv6 form always ends in `:port`.
      ["2001:db8:85a3::8a2e:370:abcd", "2001:db8:85a3::8a2e:370:abcd"],
      ["2001:db8::1:4444", "2001:db8::1"],
      ["2001:db8::1:44444", "2001:db8::1"],
      ["::1:4444", "::1"],
      ["::1:44444", "::1"],
    ] as const)
      expect(cloudFrontViewerAddress(value)).toBe(expected);
  });

  it("uses the final colon for an unbracketed IPv6 address", () => {
    // If the port were treated as part of the address, these would be three
    // different rate-limit keys for the same viewer.
    expect(cloudFrontViewerAddress("2001:db8::1:1234")).toBe("2001:db8::1");
    expect(cloudFrontViewerAddress("2001:db8::1:12345")).toBe("2001:db8::1");
  });

  it("rejects malformed or ambiguous values instead of storing them", () => {
    for (const value of [
      undefined,
      "",
      "not-an-ip",
      "203.0.113.42:not-a-port",
      "203.0.113.42:0",
      "203.0.113.42:65536",
      "[2001:db8::1]",
      "[2001:db8::1]:bad",
      "[2001:db8::1",
      "2001:db8::1:extra",
    ])
      expect(cloudFrontViewerAddress(value)).toBeNull();
  });

  it("validates an already-extracted boundary address", () => {
    expect(isValidClientAddress("203.0.113.42")).toBe(true);
    expect(isValidClientAddress(" 2001:db8::1 ")).toBe(true);
    expect(isValidClientAddress("203.0.113.42:443")).toBe(false);
    expect(isValidClientAddress(undefined)).toBe(false);
  });
});
