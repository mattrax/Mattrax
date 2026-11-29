import { Option } from "effect";
import { parseAppleRestrictedSoftwareEnforcement } from "@mattrax/dm-apple";
import type { AppleRestrictedSoftwareEnforcement } from "@mattrax/dm-apple";

/**
 * The stored restricted-software columns the macOS profile builder reads.
 *
 * A rule row stores `matchType` and `action` as text. Rows written before the
 * capability split, or by a different platform, can hold values the agent
 * cannot enforce, so they are decoded rather than cast.
 */
export type AppleRestrictedSoftwareRule = {
  readonly id: string;
  readonly name: string;
  readonly matchType: string;
  readonly action: string;
  readonly matchValue: string;
  readonly message: string | null;
};

export type AppleRestrictedSoftwareCandidate<Rule extends AppleRestrictedSoftwareRule> = {
  readonly rule: Rule;
  readonly enforcement: AppleRestrictedSoftwareEnforcement;
};

export type AppleRestrictedSoftwarePlan<Rule extends AppleRestrictedSoftwareRule> = {
  readonly candidates: ReadonlyArray<AppleRestrictedSoftwareCandidate<Rule>>;
  /** Rows whose stored values the macOS agent cannot enforce. */
  readonly skipped: ReadonlyArray<Rule>;
};

/**
 * Select the rules that become `com.mattrax.restricted-software` profiles.
 *
 * Detection-only capabilities never become profiles, and an unknown stored
 * match type or action is skipped instead of producing a profile that enforces
 * the wrong thing. The caller logs the skipped rows and removes profiles that
 * are no longer desired, so a legacy rule is never silently enforced.
 */
export const planAppleRestrictedSoftwareCandidates = <Rule extends AppleRestrictedSoftwareRule>(
  rules: ReadonlyArray<{
    readonly rule: Rule;
    readonly capability: { readonly mode: string };
  }>,
): AppleRestrictedSoftwarePlan<Rule> => {
  const candidates: Array<AppleRestrictedSoftwareCandidate<Rule>> = [];
  const skipped: Array<Rule> = [];

  for (const { rule, capability } of rules) {
    if (capability.mode !== "agent") continue;

    const enforcement = parseAppleRestrictedSoftwareEnforcement(rule);

    if (Option.isNone(enforcement)) {
      skipped.push(rule);
      continue;
    }

    candidates.push({ rule, enforcement: enforcement.value });
  }

  return { candidates, skipped };
};
