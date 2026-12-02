import { describe, expect, it } from "vitest";
import {
  APPLE_WATCH_PAIRING_REQUIRED,
  isAppleWatchDevice,
  isAppleWatchModel,
  isAppleWatchOs,
  needsAppleWatchPairing,
} from "./appleWatch.js";

describe("Apple Watch recognition", () => {
  it("recognises Watch model identifiers and watchOS inventory", () => {
    expect(isAppleWatchModel("Watch6,1")).toBe(true);
    expect(isAppleWatchModel("Watch7,4")).toBe(true);
    expect(isAppleWatchModel("Apple Watch Series 9")).toBe(true);
    expect(isAppleWatchModel("iPhone16,1")).toBe(false);
    expect(isAppleWatchModel("MacBookPro18,2")).toBe(false);
    expect(isAppleWatchModel(null)).toBe(false);

    expect(isAppleWatchOs("watchOS")).toBe(true);
    expect(isAppleWatchOs(" watchos ")).toBe(true);
    expect(isAppleWatchOs("iOS")).toBe(false);

    expect(
      isAppleWatchDevice({ proto: "apple", model: "Watch6,1", osEdition: "watchOS" }),
    ).toBe(true);
    expect(isAppleWatchDevice({ proto: "apple", osEdition: "watchOS" })).toBe(true);
    expect(isAppleWatchDevice({ proto: "android", model: "Watch6,1" })).toBe(false);
  });

  it("only asks for the pairing token when the watch has not sent one", () => {
    expect(
      needsAppleWatchPairing({
        model: "Watch6,1",
        osVersion: "10.0",
        hasPairingToken: false,
      }),
    ).toBe(true);
    expect(
      needsAppleWatchPairing({
        model: "Watch6,1",
        osVersion: "10.0",
        hasPairingToken: true,
      }),
    ).toBe(false);
    // An iPhone enrolling normally is not a watch and must not be rejected.
    expect(
      needsAppleWatchPairing({ model: "iPhone16,1", hasPairingToken: false }),
    ).toBe(false);
    expect(APPLE_WATCH_PAIRING_REQUIRED).toMatch(/paired, supervised iPhone/);
  });
});
