import { describe, expect, it } from "vite-plus/test";
import { encodePath, redact, redactPath } from "./analytics";

const ORIGIN = "https://manage.mattrax.app";

describe("analytics redaction", () => {
  it("strips queries and masks enrollment and handoff tokens on this origin", () => {
    expect(
      redact(
        {
          $current_url: `${ORIGIN}/handoff/abc123?code=secret`,
          $pathname: "/enroll/tnt_secret",
          other: "https://example.com/enroll/tnt_secret",
          count: 7,
        },
        ORIGIN,
      ),
    ).toEqual({
      $current_url: `${ORIGIN}/handoff/:id`,
      $pathname: "/enroll/:tenant",
      other: "https://example.com/enroll/tnt_secret",
      count: 7,
    });
  });

  it("leaves ordinary paths and encodes proxy paths without padding", () => {
    expect(redactPath("/devices/one")).toBe("/devices/one");
    expect(encodePath("/e/")).toBe("L2Uv");
  });
});
