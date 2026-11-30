import { Effect } from "effect";
import { describe, expect, it } from "vitest";
import { ApnsService } from "@mattrax/apns";
import { hostedRelayApns, resolveHostApns } from "./apnsRuntime.js";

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

describe("host APNs transport selection", () => {
  it("prefers the host-supplied direct transport and does not build the relay", () => {
    const direct = ApnsService.of({
      available: true,
      transport: "node",
      push: () => Effect.void,
    });
    let fallbacks = 0;

    const selected = resolveHostApns(direct, () => {
      fallbacks++;
      return hostedRelayApns({ relayUrl: "https://services.test/v1/apns/push" });
    });

    expect(selected).toBe(direct);
    expect(fallbacks).toBe(0);
  });

  it("falls back to the Worker relay when the host supplies nothing", () => {
    const selected = resolveHostApns(undefined, () =>
      hostedRelayApns({
        relayUrl: "https://services.test/v1/apns/push",
        servicesToken: "services-token",
      }),
    );

    expect(selected).toMatchObject({ transport: "relay", available: true });
  });
});
