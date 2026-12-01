import { describe, expect, it } from "vitest";
import { planAppleRestrictedSoftwareCandidates } from "../restrictedSoftwareDelivery.js";
import type { AppleRestrictedSoftwareRule } from "../restrictedSoftwareDelivery.js";

const rule = (overrides: Partial<AppleRestrictedSoftwareRule> & { id: string }) => ({
  id: overrides.id,
  name: overrides.name ?? "Block example",
  matchType: overrides.matchType ?? "bundle-id",
  action: overrides.action ?? "delete-app",
  matchValue: overrides.matchValue ?? "com.example.Banned",
  message: overrides.message ?? null,
});

describe("planAppleRestrictedSoftwareCandidates", () => {
  it("plans an enforceable row and reports a legacy row as skipped", () => {
    const plan = planAppleRestrictedSoftwareCandidates([
      {
        rule: rule({ id: "rule-valid", matchType: "bundle-id", action: "delete-app" }),
        capability: { mode: "agent" },
      },
      {
        rule: rule({ id: "rule-legacy", matchType: "msi-product-code", action: "kill-process" }),
        capability: { mode: "agent" },
      },
    ]);

    expect(plan.candidates.map(({ rule: candidate }) => candidate.id)).toEqual(["rule-valid"]);
    expect(plan.candidates[0]?.enforcement).toEqual({
      matchType: "bundle-id",
      action: "delete-app",
    });
    expect(plan.skipped.map(({ id }) => id)).toEqual(["rule-legacy"]);
  });

  it("skips an action the macOS agent cannot perform", () => {
    const plan = planAppleRestrictedSoftwareCandidates([
      {
        rule: rule({ id: "rule-block", matchType: "bundle-id", action: "block-install" }),
        capability: { mode: "agent" },
      },
    ]);

    expect(plan.candidates).toEqual([]);
    expect(plan.skipped.map(({ id }) => id)).toEqual(["rule-block"]);
  });

  it("leaves detection-only rows out of both plans so they are not logged as invalid", () => {
    const plan = planAppleRestrictedSoftwareCandidates([
      {
        rule: rule({ id: "rule-detect", matchType: "block-install", action: "block-install" }),
        capability: { mode: "detect" },
      },
    ]);

    expect(plan.candidates).toEqual([]);
    expect(plan.skipped).toEqual([]);
  });
});
