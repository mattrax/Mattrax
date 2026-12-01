import { describe, expect, it } from "vitest";
import {
  EDGE_ORIGIN_SECRET_HEADER,
  constantTimeEqual,
  edgeRequestIsTrusted,
  parseEdgeMode,
  parseEdgeOriginSecret,
  resolveEdgeConfig,
} from "./edge.js";

const secret = "a".repeat(48);

describe("edge configuration", () => {
  it("stays off by default", () => {
    expect(parseEdgeMode(undefined)).toBe("off");
    expect(parseEdgeMode("")).toBe("off");
    expect(parseEdgeMode(" off ")).toBe("off");
    expect(resolveEdgeConfig(undefined, undefined)).toEqual({ mode: "off" });
  });

  it("accepts only the supported adapter name", () => {
    expect(parseEdgeMode("cloudfront")).toBe("cloudfront");
    expect(parseEdgeMode(" CloudFront ")).toBe("cloudfront");
    expect(() => parseEdgeMode("cloudflare")).toThrow(/MATTRAX_EDGE/);
  });

  it("requires a strong origin secret when the adapter is enabled", () => {
    expect(() => resolveEdgeConfig("cloudfront", undefined)).toThrow(/MATTRAX_EDGE_ORIGIN_SECRET/);
    expect(() => resolveEdgeConfig("cloudfront", "short")).toThrow(/at least 32/);
    expect(resolveEdgeConfig("cloudfront", `  ${secret}  `)).toEqual({
      mode: "cloudfront",
      originSecret: secret,
    });
  });

  it("does not require a secret when edge mode is off", () => {
    expect(parseEdgeOriginSecret(undefined)).toBeUndefined();
    expect(resolveEdgeConfig("off", "ignored")).toEqual({ mode: "off" });
  });
});

describe("edge origin secret matching", () => {
  it("compares the exact value in constant time", () => {
    expect(constantTimeEqual(secret, secret)).toBe(true);
    expect(constantTimeEqual(`${secret}x`, secret)).toBe(false);
    expect(constantTimeEqual(secret.slice(1), secret)).toBe(false);
    expect(constantTimeEqual("", secret)).toBe(false);
  });

  it("requires the configured header and rejects every other source", () => {
    expect(edgeRequestIsTrusted({ [EDGE_ORIGIN_SECRET_HEADER]: secret }, secret)).toBe(true);
    expect(edgeRequestIsTrusted({ [EDGE_ORIGIN_SECRET_HEADER]: ` ${secret} ` }, secret)).toBe(true);
    expect(edgeRequestIsTrusted({}, secret)).toBe(false);
    expect(edgeRequestIsTrusted({ "x-other": secret }, secret)).toBe(false);
    expect(edgeRequestIsTrusted({ [EDGE_ORIGIN_SECRET_HEADER]: "wrong" }, secret)).toBe(false);
    expect(new Headers({ [EDGE_ORIGIN_SECRET_HEADER]: secret }).get("x-mattrax-edge-secret")).toBe(
      secret,
    );
    expect(edgeRequestIsTrusted(new Headers({ [EDGE_ORIGIN_SECRET_HEADER]: secret }), secret)).toBe(
      true,
    );
  });
});
