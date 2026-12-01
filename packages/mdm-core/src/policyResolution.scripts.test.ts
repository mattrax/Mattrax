import { describe, expect, it } from "vitest";
import { resolveEffectivePolicy } from "./policyResolution.ts";
import type { PolicyResolutionInput } from "./policyResolution.ts";

const updatedAt = "2026-01-01T00:00:00.000Z";

const base = (): PolicyResolutionInput => ({
  deviceId: "device-1",
  groups: [],
  groupAssignments: [],
  deviceAssignments: [
    { policyId: "policy-low", mode: "include" },
    { policyId: "policy-high", mode: "include" },
  ],
  policies: [
    { id: "policy-low", name: "Low", priority: 0, updatedAt },
    { id: "policy-high", name: "High", priority: 10, updatedAt },
  ],
  configurations: [
    { policyId: "policy-low", kind: "mttx.apple.script.sc_one" },
    { policyId: "policy-high", kind: "mttx.apple.script.sc_two" },
  ],
});

describe("script configuration resolution", () => {
  it("unions scripts from policies instead of replacing the lower-priority list", () => {
    const result = resolveEffectivePolicy(base());

    expect(result.configurations.map((configuration) => configuration.kind).sort()).toEqual([
      "mttx.apple.script.sc_one",
      "mttx.apple.script.sc_two",
    ]);
  });

  it("still picks one winner when the same script is in two policies", () => {
    const input = base();
    const result = resolveEffectivePolicy({
      ...input,
      configurations: [
        ...input.configurations,
        { policyId: "policy-high", kind: "mttx.apple.script.sc_one" },
      ],
    });

    expect(result.configurations).toHaveLength(2);
    expect(
      result.configurations.find((configuration) => configuration.kind === "mttx.apple.script.sc_one")
        ?.policyId,
    ).toBe("policy-high");
  });

  it("removes a script whose policy is excluded", () => {
    const result = resolveEffectivePolicy({
      ...base(),
      deviceAssignments: [
        { policyId: "policy-low", mode: "exclude" },
        { policyId: "policy-high", mode: "include" },
      ],
    });

    expect(result.configurations.map((configuration) => configuration.kind)).toEqual([
      "mttx.apple.script.sc_two",
    ]);
  });
});
