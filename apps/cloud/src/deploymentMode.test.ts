import { describe, expect, it } from "vitest";
import { isHostedDeployment } from "./deploymentMode.js";

describe("deployment mode wiring", () => {
  it("ignores the Worker runtime metadata on a self-hosted container", () => {
    const env = {
      // Present on both Cloudflare and the Docker image's embedded runtime.
      CF_VERSION_METADATA: { id: "worker-version" },
      MATTRAX_CLOUD: undefined,
    };

    expect(isHostedDeployment(env)).toBe(false);
  });

  it("uses the explicit MATTRAX_CLOUD flag", () => {
    expect(isHostedDeployment({ MATTRAX_CLOUD: "true" })).toBe(true);
    expect(isHostedDeployment({ MATTRAX_CLOUD: "1" })).toBe(true);
    expect(isHostedDeployment({ MATTRAX_CLOUD: "false" })).toBe(false);
  });
});
