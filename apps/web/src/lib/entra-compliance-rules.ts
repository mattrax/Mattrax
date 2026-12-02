import {
  ENTRA_COMPLIANCE_RULE_IDS,
  completeEntraComplianceRule,
} from "@mattrax/enterprise-domain";
import type {
  EntraComplianceRule,
  EntraComplianceRuleId,
} from "@mattrax/enterprise-domain";

/**
 * Pure edits for the ordered compliance-rule editor.
 *
 * The dashboard keeps a draft list and sends it in one PATCH, so every helper
 * returns a new list instead of mutating the server response. Validation stays
 * on the server (`entraComplianceRulesProblem`); these helpers only shape the
 * request.
 */
export const moveEntraComplianceRule = (
  rules: ReadonlyArray<EntraComplianceRule>,
  index: number,
  delta: number,
): ReadonlyArray<EntraComplianceRule> => {
  const target = index + delta;

  if (index < 0 || index >= rules.length || target < 0 || target >= rules.length) return rules;

  const next = [...rules];
  const [moved] = next.splice(index, 1);

  next.splice(target, 0, moved!);

  return next;
};

export const removeEntraComplianceRule = (
  rules: ReadonlyArray<EntraComplianceRule>,
  id: EntraComplianceRuleId,
): ReadonlyArray<EntraComplianceRule> => rules.filter((rule) => rule.id !== id);

export const addEntraComplianceRule = (
  rules: ReadonlyArray<EntraComplianceRule>,
  id: EntraComplianceRuleId,
): ReadonlyArray<EntraComplianceRule> =>
  rules.some((rule) => rule.id === id)
    ? rules
    : [...rules, completeEntraComplianceRule({ id, enabled: true, graceMinutes: 0 })];

export const toggleEntraComplianceRule = (
  rules: ReadonlyArray<EntraComplianceRule>,
  id: EntraComplianceRuleId,
  enabled: boolean,
): ReadonlyArray<EntraComplianceRule> =>
  rules.map((rule) => (rule.id === id ? { ...rule, enabled } : rule));

export const setEntraComplianceRuleGrace = (
  rules: ReadonlyArray<EntraComplianceRule>,
  id: EntraComplianceRuleId,
  graceMinutes: number,
): ReadonlyArray<EntraComplianceRule> =>
  rules.map((rule) => (rule.id === id ? { ...rule, graceMinutes } : rule));

export const setEntraComplianceRuleThreshold = (
  rules: ReadonlyArray<EntraComplianceRule>,
  id: EntraComplianceRuleId,
  threshold: number | undefined,
): ReadonlyArray<EntraComplianceRule> =>
  rules.map((rule) => (rule.id === id ? { ...rule, threshold } : rule));

export const setEntraComplianceRuleTarget = (
  rules: ReadonlyArray<EntraComplianceRule>,
  id: EntraComplianceRuleId,
  target: string,
): ReadonlyArray<EntraComplianceRule> =>
  rules.map((rule) => (rule.id === id ? { ...rule, target } : rule));

export const availableEntraComplianceRuleIds = (
  rules: ReadonlyArray<EntraComplianceRule>,
): ReadonlyArray<EntraComplianceRuleId> =>
  ENTRA_COMPLIANCE_RULE_IDS.filter((id) => !rules.some((rule) => rule.id === id));

export const entraComplianceRuleNeedsThreshold = (id: EntraComplianceRuleId): boolean =>
  id === "staleCheckIn" || id === "diskSpace";

export const entraComplianceRuleThresholdUnit = (id: EntraComplianceRuleId): string =>
  id === "staleCheckIn" ? "days" : "GB free";
