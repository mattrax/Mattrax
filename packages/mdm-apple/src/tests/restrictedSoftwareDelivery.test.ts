import { describe, expect, it } from "vitest";
import { restrictedSoftwareProfileDocumentIdentifier } from "@mattrax/dm-apple";
import {
  planAppleRestrictedSoftwareCandidates,
  RESTRICTED_SOFTWARE_PROFILE_FORMAT_VERSION,
  restrictedSoftwareProfileStateMatches,
} from "../restrictedSoftwareDelivery.js";
import type { AppleRestrictedSoftwareRule } from "../restrictedSoftwareDelivery.js";

const rule = (overrides: Partial<AppleRestrictedSoftwareRule> & { id: string }) => ({
  id: overrides.id,
  name: overrides.name ?? "Block example",
  matchType: overrides.matchType ?? "bundle-id",
  action: overrides.action ?? "delete-app",
  matchValue: overrides.matchValue ?? "com.example.Banned",
  message: overrides.message ?? null,
});

const updatedAt = new Date("2026-11-20T12:00:00.000Z");

const candidate = (id: string, at: Date = updatedAt) => ({
  rule: { id, updatedAt: at },
});

describe("restrictedSoftwareProfileStateMatches", () => {
  const recorded = {
    formatVersion: RESTRICTED_SOFTWARE_PROFILE_FORMAT_VERSION,
    throughCommandId: "command-1",
    serverUrl: "https://enterprise.test/api",
    tokenDigest: "token-digest",
    profiles: [
      {
        ruleId: "rule-1",
        identifier: restrictedSoftwareProfileDocumentIdentifier("rule-1"),
        digest: "digest-1",
        updatedAt: updatedAt.toISOString(),
      },
    ],
  };

  it("accepts a record that describes the same rule versions", () => {
    expect(restrictedSoftwareProfileStateMatches(recorded, [candidate("rule-1")])).toBe(true);
  });

  it("rejects a rule edit even though only the digest would change", () => {
    expect(
      restrictedSoftwareProfileStateMatches(recorded, [
        candidate("rule-1", new Date(updatedAt.getTime() + 1)),
      ]),
    ).toBe(false);
  });

  it("rejects a record written by a different profile builder version", () => {
    expect(
      restrictedSoftwareProfileStateMatches(
        { ...recorded, formatVersion: RESTRICTED_SOFTWARE_PROFILE_FORMAT_VERSION - 1 },
        [candidate("rule-1")],
      ),
    ).toBe(false);
  });

  it("rejects an added, removed or different rule", () => {
    expect(restrictedSoftwareProfileStateMatches(recorded, [])).toBe(false);
    expect(
      restrictedSoftwareProfileStateMatches(recorded, [candidate("rule-1"), candidate("rule-2")]),
    ).toBe(false);
    expect(restrictedSoftwareProfileStateMatches(recorded, [candidate("rule-2")])).toBe(false);
  });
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
