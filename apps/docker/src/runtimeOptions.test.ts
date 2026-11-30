import { describe, expect, it } from "vitest";
import { nodeApiRuntimeOptions } from "./runtimeOptions.js";

describe("Node API runtime options", () => {
  it("caches the graph and selects direct per-tenant APNs delivery", () => {
    const options = nodeApiRuntimeOptions();

    expect(options.cacheHandler).toBe(true);
    expect(options.apns).toMatchObject({ transport: "node", available: true });
  });
});
