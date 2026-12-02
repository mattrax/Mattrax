import { describe, expect, it } from "vitest";
import { resolveEffectivePolicy } from "./policyResolution.ts";
import type { PolicyResolutionInput } from "./policyResolution.ts";

const updatedAt = "2026-01-01T00:00:00.000Z";
const kind = "mttx.apple.osUpdate.macos";

const base = (): PolicyResolutionInput => ({
  deviceId: "device-1",
  groups: [],
  groupAssignments: [],
  deviceAssignments: [{ policyId: "policy-explicit", mode: "include" }],
  implicitIncludes: ["policy-implicit"],
  policies: [
    { id: "policy-implicit", name: "OS updates", priority: -1000, updatedAt },
    { id: "policy-explicit", name: "Explicit", priority: -5000, updatedAt },
  ],
  configurations: [
    { policyId: "policy-implicit", kind },
    { policyId: "policy-explicit", kind },
  ],
});

describe("implicit policy resolution", () => {
  it("loses to an explicit assignment even below the default priority", () => {
    const result = resolveEffectivePolicy(base());

    expect(result.configurations).toHaveLength(1);
    expect(result.configurations[0]?.policyId).toBe("policy-explicit");
  });

  it("is removed by an explicit device exclusion", () => {
    const result = resolveEffectivePolicy({
      ...base(),
      deviceAssignments: [{ policyId: "policy-implicit", mode: "exclude" }],
    });

    expect(result.configurations).toEqual([]);
  });
});
