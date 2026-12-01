import { Option } from "effect";
import {
  parseAppleRestrictedSoftwareEnforcement,
  restrictedSoftwareProfileDocumentIdentifier,
} from "@mattrax/dm-apple";
import type { AppleRestrictedSoftwareEnforcement } from "@mattrax/dm-apple";
import type { RestrictedSoftwareProfileState } from "@mattrax/enterprise-core";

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
 * Version of the profile document builder.
 *
 * Bump it whenever the bytes of a built `.mobileconfig` change (fields, plist
 * layout or payload values that are not derived from a rule row), so the
 * recorded state stops matching and every Mac re-installs once.
 */
export const RESTRICTED_SOFTWARE_PROFILE_FORMAT_VERSION = 1;

/**
 * Whether the recorded set still describes the rules that apply.
 *
 * Deliberately compares `updatedAt` rather than the stored digest: a digest can
 * only be produced by serialising the profile, which is exactly the work a
 * steady-state check-in must skip. Every rule edit bumps `updatedAt`, so a
 * stale record always falls back to the serialising path.
 */
export const restrictedSoftwareProfileStateMatches = (
  state: RestrictedSoftwareProfileState,
  candidates: ReadonlyArray<{
    readonly rule: { readonly id: string; readonly updatedAt: Date };
  }>,
): boolean => {
  if (state.formatVersion !== RESTRICTED_SOFTWARE_PROFILE_FORMAT_VERSION) return false;
  if (state.profiles.length !== candidates.length) return false;

  const recorded = new Map(state.profiles.map((profile) => [profile.ruleId, profile]));

  return candidates.every(({ rule }) => {
    const profile = recorded.get(rule.id);

    return (
      profile !== undefined &&
      profile.identifier === restrictedSoftwareProfileDocumentIdentifier(rule.id) &&
      profile.updatedAt === rule.updatedAt.toISOString()
    );
  });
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
