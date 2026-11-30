import { version as packageVersion } from "../package.json" with { type: "json" };
import { describe, expect, it } from "vitest";
import { serverVersion } from "./version.js";

describe("server version", () => {
  it("prefers the release version supplied by the image environment", () => {
    expect(serverVersion("1.5.0")).toBe("1.5.0");
  });

  it("strips the git tag's leading v", () => {
    expect(serverVersion("v1.5.0")).toBe("1.5.0");
  });

  it("falls back to the package version on a source build", () => {
    expect(serverVersion()).toBe(packageVersion);
    expect(serverVersion("   ")).toBe(packageVersion);
  });
});
