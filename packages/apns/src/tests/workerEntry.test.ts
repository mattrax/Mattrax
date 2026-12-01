import { describe, expect, it } from "vitest";
import * as workerEntry from "../index.js";

describe("@mattrax/apns Worker entry", () => {
  it("does not expose the direct Node transport", () => {
    // The direct transport imports node:http2. Keeping it off the default
    // entry is what makes the Worker bundle's no-direct-transport guarantee
    // structural rather than a convention.
    expect("NodePushTransport" in workerEntry).toBe(false);
    expect("ApnsServiceNode" in workerEntry).toBe(false);
    expect("ApnsServiceLive" in workerEntry).toBe(false);
  });

  it("still exposes the relay and no-op transports used by the Worker", () => {
    expect(workerEntry.RelayPushTransport).toBeTypeOf("function");
    expect(workerEntry.NoopPushTransport).toBeTypeOf("function");
  });
});
