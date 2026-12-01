import { describe, expect, it } from "vitest";
import { TENANT_LOGO_MAX_LENGTH, validateTenantBranding } from "./branding.js";

const logo = (length: number) =>
  "data:image/png;base64," + "a".repeat(Math.max(0, length - "data:image/png;base64,".length));

describe("tenant branding validation", () => {
  it("rejects an encoded logo that would overflow the TEXT column", () => {
    expect(validateTenantBranding({ logo: logo(TENANT_LOGO_MAX_LENGTH) })).not.toHaveProperty(
      "logo",
    );
    expect(validateTenantBranding({ logo: logo(TENANT_LOGO_MAX_LENGTH + 1) }).logo).toContain(
      "too large",
    );
  });

  it("keeps rejecting unsafe logo schemes before size is considered", () => {
    expect(validateTenantBranding({ logo: "javascript:alert(1)" }).logo).toContain("http(s) URL");
  });

  it("rejects backslash-host paths the browser could treat as protocol-relative", () => {
    expect(validateTenantBranding({ logo: String.raw`/\evil.example/icon.png` }).logo).toContain(
      "http(s) URL",
    );
  });
});
