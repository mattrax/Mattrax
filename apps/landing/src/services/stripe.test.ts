import { describe, expect, it } from "vite-plus/test";
import { stripeApiKey } from "./stripe";

describe("stripe api key", () => {
  it("uses the configured key in every environment", () => {
    expect(stripeApiKey("sk_live_configured", false)).toBe("sk_live_configured");
    expect(stripeApiKey(" sk_test_configured ", true)).toBe("sk_test_configured");
  });

  it("uses a local placeholder only in development", () => {
    expect(stripeApiKey(undefined, true)).toBe("sk_test_local_placeholder");
    expect(stripeApiKey("  ", true)).toBe("sk_test_local_placeholder");
  });

  it("fails clearly outside development when the key is missing", () => {
    expect(() => stripeApiKey(undefined, false)).toThrow("STRIPE_API_KEY is not set.");
    expect(() => stripeApiKey("", false)).toThrow("STRIPE_API_KEY is not set.");
  });
});
