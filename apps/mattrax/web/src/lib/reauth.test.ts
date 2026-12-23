import { describe, expect, it } from "vite-plus/test";
import { RENEW_COOLDOWN_MS, renewFields } from "~/lib/reauth";

const expired = {
  status: 401,
  code: "session-expired",
  signIn: { provider: "tnt_1/entra", tenant: "tnt_1" },
  pathname: "/t/tnt_1",
  search: "?tab=devices",
  lastAttempt: undefined,
  now: 1_000_000,
};

describe("renewFields", () => {
  it("signs in again through the named provider and returns to the current page", () => {
    expect(renewFields(expired)).toEqual({
      provider: "tnt_1/entra",
      tenant: "tnt_1",
      return_to: "/t/tnt_1?tab=devices",
    });
  });

  it("omits the tenant for the server's provider", () => {
    expect(renewFields({ ...expired, signIn: { provider: "server" } })).toEqual({
      provider: "server",
      tenant: undefined,
      return_to: "/t/tnt_1?tab=devices",
    });
  });

  it("only renews an expired session the server named a provider for", () => {
    expect(renewFields({ ...expired, code: "unauthorized" })).toBeNull();
    expect(renewFields({ ...expired, code: "session-revoked" })).toBeNull();
    expect(renewFields({ ...expired, status: 403, code: "origin-mismatch" })).toBeNull();
    expect(renewFields({ ...expired, signIn: undefined })).toBeNull();
  });

  it("never redirects from sign-in, approval, enrollment or error pages", () => {
    for (const pathname of ["/login", "/login/tnt_1", "/approvals/a", "/enroll/t", "/error"]) {
      expect(renewFields({ ...expired, pathname })).toBeNull();
    }
  });

  it("tries once per cooldown so a failing sign-in can't loop", () => {
    const now = expired.now;
    expect(renewFields({ ...expired, lastAttempt: now - RENEW_COOLDOWN_MS + 1 })).toBeNull();
    expect(renewFields({ ...expired, lastAttempt: now - RENEW_COOLDOWN_MS })).not.toBeNull();
  });
});
