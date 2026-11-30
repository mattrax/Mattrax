import { describe, expect, it } from "vitest";
import { apnsIdentityPresentation } from "./apns-identity-presentation";

describe("APNs identity presentation", () => {
  it("renders every API state without falling through to ready", () => {
    const states = [
      "not_configured",
      "not_subscribed",
      "pending_approval",
      "approved",
      "revoked",
      "expired",
      "error",
    ] as const;

    for (const state of states)
      expect(apnsIdentityPresentation(state).label.length).toBeGreaterThan(0);

    expect(apnsIdentityPresentation("approved").tone).toBe("success");
    expect(apnsIdentityPresentation("pending_approval").tone).toBe("warning");
    expect(apnsIdentityPresentation("revoked").tone).toBe("danger");
    expect(apnsIdentityPresentation("expired").tone).toBe("danger");
    expect(apnsIdentityPresentation("error").tone).toBe("danger");
    expect(apnsIdentityPresentation("not_subscribed").label).toBe("Subscription required");
  });
});
