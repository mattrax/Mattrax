import { describe, expect, it } from "vitest";
import { deleteTenantConfirmationMatches } from "./tenant-deletion";

describe("delete tenant confirmation", () => {
  const name = "Acme School Inc";

  it.each([
    ["exact name", "Acme School Inc", true],
    ["outer whitespace", "  Acme School Inc\n", true],
    ["empty", "", false],
    ["whitespace only", "   ", false],
    ["slug instead of name", "acme-school", false],
    ["lowercase name", "acme school inc", false],
    ["partial name", "Acme School", false],
    ["typo", "Acme Schol Inc", false],
    ["extra suffix", "Acme School Inc!", false],
  ])("handles %s", (_label, typed, expected) => {
    expect(deleteTenantConfirmationMatches(name, typed)).toBe(expected);
  });

  it("never matches when the tenant name has not loaded", () => {
    expect(deleteTenantConfirmationMatches("", "")).toBe(false);
    expect(deleteTenantConfirmationMatches("  ", "  ")).toBe(false);
  });
});
