import { describe, expect, it } from "vitest";
import { redactSecrets, redactToken } from "./redact.ts";

describe("secret redaction", () => {
  it("keeps only a token suffix", () => {
    expect(redactToken("mtx_abcdefghijkl")).toBe("mtx_…ijkl");
    expect(redactToken(undefined)).toBe("(none)");
  });

  it("scrubs API and bearer tokens from error text", () => {
    expect(redactSecrets("rejected mtx_abcdef123456 for request")).toBe(
      "rejected mtx_…3456 for request",
    );
    expect(redactSecrets("Authorization: Bearer abcdefghijklmnop")).toBe(
      "Authorization: Bearer …mnop",
    );
  });

  it("redacts signed tenant tokens in discovery URLs", () => {
    const url =
      "https://mattrax.test/mdm/windows/discovery?tenant=mttxw1.eyJhbGciOiJIUzI1NiJ9.signature&mode=autopilot";

    const redacted = redactSecrets(`Windows discovery URL: ${url}`);

    expect(redacted).not.toContain("mttxw1.eyJhbGciOiJIUzI1NiJ9.signature");
    expect(redacted).not.toContain("eyJhbGciOiJIUzI1NiJ9");
    expect(redacted).toContain("/mdm/windows/discovery?tenant=mttxw1.…");
    expect(redacted).toContain("&mode=autopilot");
  });

  it("redacts federated Windows tenant tokens", () => {
    expect(redactSecrets("token mttxw2.abcdefghijklmnop")).toBe("token mttxw2.…mnop");
  });

  it("redacts common secret query parameters case-insensitively", () => {
    const redacted = redactSecrets(
      "https://mattrax.test/callback?Token=secret-value&state=keep&client_secret=other-secret",
    );

    expect(redacted).not.toContain("secret-value");
    expect(redacted).not.toContain("other-secret");
    expect(redacted).toContain("state=keep");
  });

  it("accepts a percent-encoded equals as a query separator", () => {
    expect(redactSecrets("https://mattrax.test/callback?access_token%3Dsecret-value")).toBe(
      "https://mattrax.test/callback?access_token%3D…alue",
    );
  });

  it("leaves ordinary URL parameters alone", () => {
    const url = "https://mattrax.test/docs?code=sample&key=value&tenant=acme&sig=countersign";

    expect(redactSecrets(url)).toBe(url);
  });

  it("is idempotent and keeps the visible suffix", () => {
    const once = redactSecrets("https://mattrax.test/?token=abcdefghijklmnop");

    expect(redactSecrets(once)).toBe(once);
    expect(once).toContain("token=…mnop");
  });
});
