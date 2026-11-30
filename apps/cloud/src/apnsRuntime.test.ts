import { describe, expect, it } from "vitest";
import { hostedRelayApns } from "./apnsRuntime.js";

describe("hosted APNs relay selection", () => {
  it("signs with the hosted services token", () => {
    const apns = hostedRelayApns({
      relayUrl: "https://services.test/v1/apns/push",
      servicesToken: "services-token",
    });

    expect(apns).toMatchObject({ transport: "relay", available: true });
  });

  it("uses the licence key for a self-hosted relay fallback", () => {
    const apns = hostedRelayApns({
      relayUrl: "https://services.test/v1/apns/push",
      licenseKey: "mtx_lic_test",
    });

    expect(apns).toMatchObject({ transport: "relay", available: true });
  });

  it("reports unavailable without a relay credential", () => {
    const apns = hostedRelayApns({ relayUrl: "https://services.test/v1/apns/push" });

    expect(apns).toMatchObject({ transport: "noop", available: false });
  });
});
