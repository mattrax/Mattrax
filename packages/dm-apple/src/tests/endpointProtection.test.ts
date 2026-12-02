import { describe, expect, it } from "vitest";
import {
  ENDPOINT_PROTECTION_PROFILE_IDENTIFIER,
  MATTRAX_ENDPOINT_PROTECTION_PAYLOAD_TYPE,
  buildEndpointProtectionProfile,
} from "../endpointProtection.js";

describe("endpoint-protection profile", () => {
  it("carries the collector credentials and cadence", async () => {
    const bytes = await buildEndpointProtectionProfile({
      serverUrl: "https://mattrax.test/api",
      deviceToken: "mttx_sa1_device.signature",
      intervalSeconds: 900,
    });
    const text = new TextDecoder().decode(bytes);

    expect(text).toContain("<plist");
    expect(text).toContain(MATTRAX_ENDPOINT_PROTECTION_PAYLOAD_TYPE);
    expect(text).toContain(ENDPOINT_PROTECTION_PROFILE_IDENTIFIER);
    expect(text).toContain("https://mattrax.test/api");
    expect(text).toContain("mttx_sa1_device.signature");
    expect(text).toContain("<key>IntervalSeconds</key>");
    expect(text).toContain("<integer>900</integer>");
  });

  it("clamps an absurd cadence instead of trusting it", async () => {
    const bytes = await buildEndpointProtectionProfile({
      serverUrl: "https://mattrax.test/api",
      deviceToken: "token",
      intervalSeconds: 1,
    });

    expect(new TextDecoder().decode(bytes)).toContain("<integer>60</integer>");
  });
});
