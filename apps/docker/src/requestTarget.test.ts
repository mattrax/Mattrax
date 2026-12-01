import { describe, expect, it } from "vitest";
import { pathnameFromRequestTarget } from "./requestTarget.js";

const origin = new URL("https://mattrax.example.com");

describe("Node request target parsing", () => {
  it("accepts origin-form paths and queries", () => {
    for (const [target, pathname] of [
      ["/", "/"],
      ["/api/v1/me?x=1", "/api/v1/me"],
      ["/mdm/windows/management?tenant=a", "/mdm/windows/management"],
      ["/%2f%2f", "/%2f%2f"],
    ] as const)
      expect(pathnameFromRequestTarget(target, origin)).toBe(pathname);
  });

  it("rejects malformed, absolute, authority, asterisk and scheme-relative targets", () => {
    for (const target of [
      undefined,
      "",
      "//",
      "///",
      "http://",
      "http://[",
      "https://mattrax.example.com/api",
      "*",
      "?x",
      "mattrax.example.com",
      "/foo#fragment",
    ])
      expect(pathnameFromRequestTarget(target, origin)).toBeNull();
  });
});
