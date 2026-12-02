import { describe, expect, it } from "vitest";
import type { EntraComplianceRule } from "@mattrax/enterprise-domain";
import {
  addEntraComplianceRule,
  availableEntraComplianceRuleIds,
  moveEntraComplianceRule,
  removeEntraComplianceRule,
  setEntraComplianceRuleGrace,
  setEntraComplianceRuleTarget,
  setEntraComplianceRuleThreshold,
  toggleEntraComplianceRule,
} from "./entra-compliance-rules";

const rule = (overrides: Partial<EntraComplianceRule> = {}): EntraComplianceRule => ({
  id: "managed",
  enabled: true,
  graceMinutes: 0,
  ...overrides,
});

describe("Entra compliance rule editor", () => {
  it("adds a rule with its threshold default and never duplicates it", () => {
    const withDisk = addEntraComplianceRule([rule()], "diskSpace");

    expect(withDisk.map((entry) => entry.id)).toEqual(["managed", "diskSpace"]);
    expect(withDisk[1]?.threshold).toBe(10);
    expect(addEntraComplianceRule(withDisk, "diskSpace")).toBe(withDisk);
  });

  it("removes, toggles and reports which rules can still be added", () => {
    const rules = [rule(), rule({ id: "osMinimum" })];

    expect(removeEntraComplianceRule(rules, "managed").map((entry) => entry.id)).toEqual([
      "osMinimum",
    ]);
    expect(toggleEntraComplianceRule(rules, "managed", false)[0]?.enabled).toBe(false);
    expect(availableEntraComplianceRuleIds(rules)).not.toContain("managed");
    expect(availableEntraComplianceRuleIds(rules)).not.toContain("osMinimum");
    expect(availableEntraComplianceRuleIds(rules)).toContain("encryption");
  });

  it("reorders in both directions and ignores out-of-range moves", () => {
    const rules = [rule(), rule({ id: "osMinimum" }), rule({ id: "staleCheckIn" })];
    const movedUp = moveEntraComplianceRule(rules, 1, -1);
    const movedDown = moveEntraComplianceRule(rules, 1, 1);

    expect(movedUp.map((entry) => entry.id)).toEqual(["osMinimum", "managed", "staleCheckIn"]);
    expect(movedDown.map((entry) => entry.id)).toEqual(["managed", "staleCheckIn", "osMinimum"]);
    expect(moveEntraComplianceRule(rules, 0, -1)).toBe(rules);
    expect(moveEntraComplianceRule(rules, 2, 1)).toBe(rules);
  });

  it("edits grace, thresholds and targets without mutating the server response", () => {
    const rules = [rule(), rule({ id: "requiredApp", target: "com.example.old" })];
    const graced = setEntraComplianceRuleGrace(rules, "managed", 45);
    const threshold = setEntraComplianceRuleThreshold(rules, "requiredApp", 3);
    const target = setEntraComplianceRuleTarget(rules, "requiredApp", "com.example.new");

    expect(graced[0]?.graceMinutes).toBe(45);
    expect(rules[0]?.graceMinutes).toBe(0);
    expect(threshold[1]?.threshold).toBe(3);
    expect(target[1]?.target).toBe("com.example.new");
    expect(rules[1]?.target).toBe("com.example.old");
  });
});
