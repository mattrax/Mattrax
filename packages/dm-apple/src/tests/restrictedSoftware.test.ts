import { describe, expect, it } from "vitest";
import { Option, Schema } from "effect";
import {
  AppleRestrictedSoftwareEnforcement,
  parseAppleRestrictedSoftwareEnforcement,
} from "../restrictedSoftware.js";
import type {
  RestrictedSoftwareAgentAction,
  RestrictedSoftwareAgentMatchType,
} from "../restrictedSoftware.js";

const rule = (matchType: string, action: string) => ({ matchType, action });

describe("parseAppleRestrictedSoftwareEnforcement", () => {
  it.each<[RestrictedSoftwareAgentMatchType, RestrictedSoftwareAgentAction]>([
    ["bundle-id", "kill-process"],
    ["bundle-id", "delete-app"],
    ["process-name", "kill-process"],
    ["process-name", "delete-app"],
  ])("accepts an enforceable %s/%s rule", (matchType, action) => {
    const decoded = parseAppleRestrictedSoftwareEnforcement(rule(matchType, action));

    expect(Option.getOrNull(decoded)).toEqual({ matchType, action });
  });

  it.each([
    ["msi-product-code", "kill-process"],
    ["android-package", "delete-app"],
    ["bundle-id", "block-install"],
    ["process-name", "unknown-action"],
  ])("skips the unenforceable legacy row %s/%s", (matchType, action) => {
    expect(Option.isNone(parseAppleRestrictedSoftwareEnforcement(rule(matchType, action)))).toBe(
      true,
    );
  });

  it("decodes only the enforcement columns from a persisted rule row", () => {
    const decoded = Schema.decodeUnknownSync(AppleRestrictedSoftwareEnforcement)({
      id: "rule-1",
      organizationId: "org-1",
      platform: "apple",
      name: "Block example",
      matchType: "bundle-id",
      matchValue: "com.example.Banned",
      action: "delete-app",
    });

    expect(decoded).toEqual({ matchType: "bundle-id", action: "delete-app" });
  });
});
