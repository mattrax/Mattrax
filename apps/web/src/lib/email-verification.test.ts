import { describe, expect, it } from "vitest";
import { needsMattraxEmailVerification } from "./email-verification";

describe("email verification provenance", () => {
  it("asks legacy and IdP-verified accounts to verify with Mattrax", () => {
    expect(needsMattraxEmailVerification({})).toBe(true);
    expect(needsMattraxEmailVerification({ emailVerifiedBy: null })).toBe(true);
    expect(needsMattraxEmailVerification({ emailVerifiedBy: "idp" })).toBe(true);
    expect(needsMattraxEmailVerification({ emailVerifiedBy: "mattrax" })).toBe(false);
  });
});
