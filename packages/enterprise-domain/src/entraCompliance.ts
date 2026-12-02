import { Schema } from "effect";
import type { DeviceHealth, DeviceHealthLevel, DeviceHealthReason } from "./Device.js";
import { osPolicyPlatformForDevice } from "./osPolicy.js";
import type { OsComplianceInfo, OsPolicyPlatform } from "./osPolicy.js";

/**
 * Entra ID device compliance signalling.
 *
 * Mattrax health is an internal rollup. This module defines the tenant policy
 * mapping and the stable, provider-shaped result an Entra adapter can report,
 * so Conditional Access can gate access on the same evidence the device page
 * shows. It is deliberately pure: the backend resolves the device, health and
 * OS-policy rows, then applies the clock/grace rules here.
 *
 * Two delivery mechanisms exist, and they are not interchangeable:
 *
 * - Windows devices joined to Entra can have `isCompliant`/`isManaged` updated
 *   on the Entra device object through Microsoft Graph. Microsoft only permits
 *   this for Intune or an approved MDM app for Windows.
 * - macOS, iOS, iPadOS and Android need Microsoft's Partner Compliance
 *   Management API. That API is only available to onboarded compliance
 *   partners, so the adapter can export the result for an operator bridge but
 *   cannot claim Conditional Access until the partner onboarding exists.
 *
 * Every unsupported platform reports that fact instead of inventing a state.
 */

export const ENTRA_COMPLIANCE_STATES = [
  "compliant",
  "non-compliant",
  "not-applicable",
  "unknown",
] as const;

export const EntraComplianceState = Schema.Literals(ENTRA_COMPLIANCE_STATES);

export type EntraComplianceState = typeof EntraComplianceState.Type;

/**
 * The platform an Entra result is for. It matches the OS-policy families so
 * the same device-to-family rules are used for both features.
 */
export const EntraCompliancePlatform = Schema.Literals([
  "macos",
  "ios",
  "ipados",
  "windows",
  "android",
] satisfies ReadonlyArray<OsPolicyPlatform>);

export type EntraCompliancePlatform = typeof EntraCompliancePlatform.Type;

export const ENTRA_COMPLIANCE_REASON_SOURCES = [
  "management",
  "health",
  "os-policy",
  "capability",
  "rule",
] as const;

export const EntraComplianceReason = Schema.Struct({
  /** Stable code such as `health.filevault_disabled` or `os.below_minimum`. */
  code: Schema.String,
  /** Short operator-facing explanation; wording may change without breaking filters. */
  label: Schema.String,
  source: Schema.Literals(ENTRA_COMPLIANCE_REASON_SOURCES),
  severity: Schema.Literals(["info", "warning", "error"]),
  /** The rule grace window has not closed yet; the downgrade is still pending. */
  graceUntil: Schema.optional(Schema.String),
});

export type EntraComplianceReason = typeof EntraComplianceReason.Type;

/**
 * Ordered compliance rules.
 *
 * A rule is a stable code plus the evidence it needs. The list order is the
 * order the reasons are emitted in, so an operator can put the check they care
 * about first. A rule that does not apply to a device's platform reports
 * `not-applicable` instead of inventing a pass or a failure.
 */
export const ENTRA_COMPLIANCE_RULE_IDS = [
  /** Enrolled, and for Apple not a BYOD user enrolment (supervised/ADE). */
  "managed",
  /** FileVault, BitLocker or Android encryption evidence. */
  "encryption",
  /** A device passcode or PIN is set. */
  "passcode",
  /** The platform firewall is enabled. */
  "firewall",
  /** Jailbreak evidence on iOS/iPadOS. */
  "jailbreak",
  /** Root evidence on Android. */
  "root",
  /** Days since the last check-in. */
  "staleCheckIn",
  /** Free disk space in GB. */
  "diskSpace",
  /** A bundle/package id appears in the installed application inventory. */
  "requiredApp",
  /** A configuration kind is applied through the device's policy scope. */
  "requiredProfile",
  /** The tenant per-platform OS minimum, using the OS-policy evidence. */
  "osMinimum",
] as const;

export const EntraComplianceRuleId = Schema.Literals(ENTRA_COMPLIANCE_RULE_IDS);

export type EntraComplianceRuleId = typeof EntraComplianceRuleId.Type;

export const EntraComplianceRule = Schema.Struct({
  id: EntraComplianceRuleId,
  enabled: Schema.Boolean,
  /** Delay this rule's downgrade. `0` inherits the tenant grace period. */
  graceMinutes: Schema.Number,
  /** `staleCheckIn`: days. `diskSpace`: free GB minimum. */
  threshold: Schema.optional(Schema.Number),
  /** `requiredApp`: bundle/package id. `requiredProfile`: configuration kind. */
  target: Schema.optional(Schema.String),
});

export type EntraComplianceRule = typeof EntraComplianceRule.Type;

/** Days allowed by a `staleCheckIn` rule. */
export const MAX_ENTRA_COMPLIANCE_STALE_DAYS = 365;

/** Free GB allowed by a `diskSpace` rule. */
export const MAX_ENTRA_COMPLIANCE_DISK_GB = 1_000_000;

/** Compact names the UI and reason labels share. */
export const ENTRA_COMPLIANCE_RULE_LABELS: Readonly<Record<EntraComplianceRuleId, string>> = {
  managed: "Managed enrollment",
  encryption: "Disk encryption",
  passcode: "Passcode or PIN",
  firewall: "Firewall",
  jailbreak: "No jailbreak",
  root: "No root",
  staleCheckIn: "Recent check-in",
  diskSpace: "Free disk space",
  requiredApp: "Required app",
  requiredProfile: "Required profile",
  osMinimum: "OS minimum",
};

/**
 * Migrated defaults. The legacy configuration only ever enforced health plus
 * the OS minimum, so the rule list must not add `managed` implicitly: doing so
 * would newly fail Apple BYOD devices without the tenant opting in.
 */
export const DEFAULT_ENTRA_COMPLIANCE_RULES: ReadonlyArray<EntraComplianceRule> = [
  { id: "osMinimum", enabled: true, graceMinutes: 0 },
];

/** The threshold a rule needs before it can be evaluated. */
export const entraComplianceRuleDefaultThreshold = (id: EntraComplianceRuleId): number | null => {
  switch (id) {
    case "staleCheckIn":
      return 7;
    case "diskSpace":
      return 10;
    default:
      return null;
  }
};

/** Fill the defaults a PATCH omitted so the stored rule is complete. */
export const completeEntraComplianceRule = (rule: EntraComplianceRule): EntraComplianceRule => {
  const threshold = entraComplianceRuleDefaultThreshold(rule.id);
  const target = rule.target?.trim();

  return {
    id: rule.id,
    enabled: rule.enabled,
    graceMinutes: rule.graceMinutes,
    ...(rule.threshold !== undefined || threshold !== null
      ? { threshold: rule.threshold ?? threshold ?? undefined }
      : {}),
    ...(target ? { target } : {}),
  };
};

/**
 * A rule that needs a target (`requiredApp`, `requiredProfile`) is incomplete
 * without one. Returning null here is only the shape check; range checks live
 * in `entraComplianceRuleProblem`.
 */
export const entraComplianceRuleNeedsTarget = (id: EntraComplianceRuleId): boolean =>
  id === "requiredApp" || id === "requiredProfile";

/**
 * Tenant mapping from Mattrax evidence to an Entra compliance state.
 *
 * `rules` is the ordered policy. The older `compliantHealthLevels` and
 * `includeOsPolicy` fields keep working: health is evaluated first, and
 * `includeOsPolicy` is kept in step with the `osMinimum` rule so a PATCH from
 * an older client cannot enable one without the other. Unknown evidence is
 * never treated as compliant unless the tenant opts in.
 */
export const EntraComplianceConfig = Schema.Struct({
  enabled: Schema.Boolean,
  /** Platforms whose result may be reported. Empty means none. */
  platforms: Schema.Array(EntraCompliancePlatform),
  compliantHealthLevels: Schema.Array(
    Schema.Literals(["healthy", "attention", "missing", "critical", "unknown"]),
  ),
  includeOsPolicy: Schema.Boolean,
  /** Report `non-compliant` rather than `unknown` when evidence is missing. */
  unknownIsNonCompliant: Schema.Boolean,
  /** Delay a downgrade for this many minutes. `0` reports immediately. */
  gracePeriodMinutes: Schema.Number,
  /** Ordered rule list; the previous fixed checks migrate into this list. */
  rules: Schema.Array(EntraComplianceRule),
  /** Publish transitions to subscribed tenant webhooks for an operator bridge. */
  reportWebhook: Schema.Boolean,
  /** Update Windows Entra device objects through Graph. */
  reportWindowsGraph: Schema.Boolean,
  /**
   * The tenant confirmed its Azure app is an approved MDM/Intune app for
   * Windows compliance writes. Graph writes are refused until this is true.
   */
  windowsGraphAcknowledged: Schema.Boolean,
  /** Scheduled evaluation cadence. `0` means manual only. */
  syncIntervalMinutes: Schema.Number,
});

export type EntraComplianceConfig = typeof EntraComplianceConfig.Type;

export const DEFAULT_ENTRA_COMPLIANCE_CONFIG = Object.freeze({
  enabled: false,
  platforms: ["macos", "ios", "ipados", "windows", "android"],
  compliantHealthLevels: ["healthy"],
  includeOsPolicy: true,
  unknownIsNonCompliant: false,
  gracePeriodMinutes: 0,
  rules: DEFAULT_ENTRA_COMPLIANCE_RULES,
  reportWebhook: true,
  reportWindowsGraph: true,
  windowsGraphAcknowledged: false,
  syncIntervalMinutes: 60,
} satisfies EntraComplianceConfig);

/** API input uses optional fields so a PATCH only changes what it names. */
export const PatchEntraComplianceRequest = Schema.Struct({
  enabled: Schema.optional(Schema.Boolean),
  platforms: Schema.optional(Schema.Array(EntraCompliancePlatform)),
  compliantHealthLevels: Schema.optional(
    Schema.Array(Schema.Literals(["healthy", "attention", "missing", "critical", "unknown"])),
  ),
  includeOsPolicy: Schema.optional(Schema.Boolean),
  unknownIsNonCompliant: Schema.optional(Schema.Boolean),
  gracePeriodMinutes: Schema.optional(Schema.Number),
  rules: Schema.optional(Schema.Array(EntraComplianceRule)),
  reportWebhook: Schema.optional(Schema.Boolean),
  reportWindowsGraph: Schema.optional(Schema.Boolean),
  windowsGraphAcknowledged: Schema.optional(Schema.Boolean),
  syncIntervalMinutes: Schema.optional(Schema.Number),
});

export type PatchEntraComplianceRequest = typeof PatchEntraComplianceRequest.Type;

/** Largest accepted values; kept here so the API and tests share them. */
export const MAX_ENTRA_COMPLIANCE_GRACE_MINUTES = 7 * 24 * 60;

export const MAX_ENTRA_COMPLIANCE_SYNC_INTERVAL_MINUTES = 525_600;

export const ENTRA_COMPLIANCE_HEALTH_LEVELS = [
  "healthy",
  "attention",
  "missing",
  "critical",
  "unknown",
] as const satisfies ReadonlyArray<DeviceHealthLevel>;

const unique = <T>(values: ReadonlyArray<T>): T[] => [...new Set(values)];

const clamp = (value: number | undefined, fallback: number, maximum: number) => {
  if (value === undefined) return fallback;
  if (!Number.isFinite(value)) return fallback;

  return Math.min(Math.max(Math.trunc(value), 0), maximum);
};

/** Duplicates are a policy ambiguity, not something to silently collapse. */
const assertUniqueRules = (rules: ReadonlyArray<EntraComplianceRule>): void => {
  const seen = new Set<string>();

  for (const rule of rules) {
    if (seen.has(rule.id))
      throw new Error(`The "${rule.id}" compliance rule appears more than once.`);

    seen.add(rule.id);
  }
};

/** Enable/disable the OS-minimum rule so the legacy field cannot drift. */
const setOsMinimumRule = (
  rules: ReadonlyArray<EntraComplianceRule>,
  enabled: boolean,
): EntraComplianceRule[] => {
  const existing = rules.some((rule) => rule.id === "osMinimum");

  if (!existing && !enabled) return [...rules];

  if (!existing)
    return [...rules, completeEntraComplianceRule({ id: "osMinimum", enabled, graceMinutes: 0 })];

  return rules.map((rule) =>
    rule.id === "osMinimum"
      ? completeEntraComplianceRule({ ...rule, enabled })
      : completeEntraComplianceRule(rule),
  );
};

const osMinimumRuleEnabled = (rules: ReadonlyArray<EntraComplianceRule>): boolean =>
  rules.some((rule) => rule.id === "osMinimum" && rule.enabled);

/**
 * Clamp one PATCH onto an existing config. Unknown/duplicate platform and
 * health values are removed rather than silently producing a policy the
 * operator did not ask for; rules are rejected by `entraComplianceConfigProblem`
 * before merge, and here they are completed with their threshold defaults.
 */
export const mergeEntraComplianceConfig = (
  current: EntraComplianceConfig,
  patch: PatchEntraComplianceRequest,
): EntraComplianceConfig => {
  if (patch.rules !== undefined) assertUniqueRules(patch.rules);

  const rules =
    patch.rules !== undefined
      ? patch.rules.map(completeEntraComplianceRule)
      : patch.includeOsPolicy !== undefined
        ? setOsMinimumRule(current.rules, patch.includeOsPolicy)
        : current.rules.map(completeEntraComplianceRule);
  const includeOsPolicy =
    patch.rules !== undefined
      ? osMinimumRuleEnabled(rules)
      : (patch.includeOsPolicy ?? current.includeOsPolicy);

  return {
    enabled: patch.enabled ?? current.enabled,
    platforms: unique(patch.platforms ?? current.platforms),
    compliantHealthLevels: unique(patch.compliantHealthLevels ?? current.compliantHealthLevels),
    includeOsPolicy,
    unknownIsNonCompliant: patch.unknownIsNonCompliant ?? current.unknownIsNonCompliant,
    gracePeriodMinutes: clamp(
      patch.gracePeriodMinutes,
      current.gracePeriodMinutes,
      MAX_ENTRA_COMPLIANCE_GRACE_MINUTES,
    ),
    rules,
    reportWebhook: patch.reportWebhook ?? current.reportWebhook,
    reportWindowsGraph: patch.reportWindowsGraph ?? current.reportWindowsGraph,
    windowsGraphAcknowledged:
      patch.windowsGraphAcknowledged ?? current.windowsGraphAcknowledged,
    syncIntervalMinutes: clamp(
      patch.syncIntervalMinutes,
      current.syncIntervalMinutes,
      MAX_ENTRA_COMPLIANCE_SYNC_INTERVAL_MINUTES,
    ),
  };
};

const isRuleId = (value: string): value is EntraComplianceRuleId =>
  (ENTRA_COMPLIANCE_RULE_IDS as ReadonlyArray<string>).includes(value);

/** Why one rule is not usable, or null when it is. */
export const entraComplianceRuleProblem = (rule: EntraComplianceRule): string | null => {
  if (!isRuleId(rule.id)) return `"${rule.id}" is not a recognised compliance rule.`;

  if (
    !Number.isInteger(rule.graceMinutes) ||
    rule.graceMinutes < 0 ||
    rule.graceMinutes > MAX_ENTRA_COMPLIANCE_GRACE_MINUTES
  )
    return `${rule.id}: grace must be a whole number of minutes between 0 and ${MAX_ENTRA_COMPLIANCE_GRACE_MINUTES}.`;

  const usesThreshold = rule.id === "staleCheckIn" || rule.id === "diskSpace";

  if (rule.threshold !== undefined && !usesThreshold)
    return `${rule.id}: this rule does not use a threshold.`;

  if (rule.id === "staleCheckIn" && rule.threshold !== undefined) {
    if (
      !Number.isInteger(rule.threshold) ||
      rule.threshold < 1 ||
      rule.threshold > MAX_ENTRA_COMPLIANCE_STALE_DAYS
    )
      return `staleCheckIn: days must be a whole number between 1 and ${MAX_ENTRA_COMPLIANCE_STALE_DAYS}.`;
  }

  if (rule.id === "diskSpace" && rule.threshold !== undefined) {
    if (
      !Number.isInteger(rule.threshold) ||
      rule.threshold < 1 ||
      rule.threshold > MAX_ENTRA_COMPLIANCE_DISK_GB
    )
      return `diskSpace: free GB must be a whole number between 1 and ${MAX_ENTRA_COMPLIANCE_DISK_GB}.`;
  }

  const usesTarget = entraComplianceRuleNeedsTarget(rule.id);

  if (rule.target !== undefined && !usesTarget)
    return `${rule.id}: this rule does not use a target.`;

  if (usesTarget && !rule.target?.trim())
    return `${rule.id}: choose the ${rule.id === "requiredApp" ? "bundle or package id" : "configuration kind"} to require.`;

  if (rule.target !== undefined && rule.target.trim().length > 255)
    return `${rule.id}: the target must be 255 characters or fewer.`;

  return null;
};

/** Why an ordered rule list is not usable, or null when it is. */
export const entraComplianceRulesProblem = (
  rules: ReadonlyArray<EntraComplianceRule>,
): string | null => {
  const seen = new Set<string>();

  for (const rule of rules) {
    const problem = entraComplianceRuleProblem(rule);

    if (problem) return problem;

    if (seen.has(rule.id)) return `The "${rule.id}" rule appears more than once.`;

    seen.add(rule.id);
  }

  return null;
};

/** A validation message for values a PATCH must reject rather than clamp. */
export const entraComplianceConfigProblem = (patch: PatchEntraComplianceRequest): string | null => {
  if (patch.platforms !== undefined && patch.platforms.length === 0)
    return "Select at least one platform, or turn reporting off.";

  if (patch.compliantHealthLevels !== undefined && patch.compliantHealthLevels.length === 0)
    return "Select at least one health level that counts as compliant, or turn reporting off.";

  if (
    patch.gracePeriodMinutes !== undefined &&
    (!Number.isInteger(patch.gracePeriodMinutes) ||
      patch.gracePeriodMinutes < 0 ||
      patch.gracePeriodMinutes > MAX_ENTRA_COMPLIANCE_GRACE_MINUTES)
  )
    return `Grace period must be a whole number of minutes between 0 and ${MAX_ENTRA_COMPLIANCE_GRACE_MINUTES}.`;

  if (
    patch.syncIntervalMinutes !== undefined &&
    (!Number.isInteger(patch.syncIntervalMinutes) ||
      patch.syncIntervalMinutes < 0 ||
      patch.syncIntervalMinutes > MAX_ENTRA_COMPLIANCE_SYNC_INTERVAL_MINUTES)
  )
    return `Sync interval must be a whole number of minutes between 0 and ${MAX_ENTRA_COMPLIANCE_SYNC_INTERVAL_MINUTES}.`;

  if (patch.rules !== undefined) return entraComplianceRulesProblem(patch.rules);

  return null;
};

/**
 * What each platform can actually deliver to Entra.
 *
 * `directGraph` is the Windows device-object path. `partnerRequired` means
 * Microsoft only accepts the state through the Partner Compliance Management
 * API, which needs partner onboarding. The UI renders this table so an
 * operator never sees "Conditional Access" promised for a platform whose
 * signal cannot reach Entra.
 */
export type EntraComplianceCapability = {
  readonly platform: EntraCompliancePlatform;
  readonly mechanism: "graph-device-object" | "partner-compliance-api";
  readonly directGraph: boolean;
  readonly partnerRequired: boolean;
  readonly description: string;
  readonly limitation: string;
};

export const ENTRA_COMPLIANCE_CAPABILITIES: Readonly<
  Record<EntraCompliancePlatform, EntraComplianceCapability>
> = {
  macos: {
    platform: "macos",
    mechanism: "partner-compliance-api",
    directGraph: false,
    partnerRequired: true,
    description:
      "Entra accepts a macOS compliance result through Microsoft's Partner Compliance Management API. The device must be registered in Entra and assigned to Mattrax as its compliance partner.",
    limitation:
      "Microsoft's partner reporting API is only available to onboarded compliance partners. Until that onboarding exists, Mattrax can export the result for an operator bridge but cannot claim Conditional Access.",
  },
  ios: {
    platform: "ios",
    mechanism: "partner-compliance-api",
    directGraph: false,
    partnerRequired: true,
    description:
      "Entra accepts an iOS compliance result through Microsoft's Partner Compliance Management API.",
    limitation:
      "Microsoft's partner reporting API is only available to onboarded compliance partners. Until that onboarding exists, Mattrax can export the result for an operator bridge but cannot claim Conditional Access.",
  },
  ipados: {
    platform: "ipados",
    mechanism: "partner-compliance-api",
    directGraph: false,
    partnerRequired: true,
    description:
      "Entra accepts an iPadOS compliance result through Microsoft's Partner Compliance Management API.",
    limitation:
      "Microsoft's partner reporting API is only available to onboarded compliance partners. Until that onboarding exists, Mattrax can export the result for an operator bridge but cannot claim Conditional Access.",
  },
  windows: {
    platform: "windows",
    mechanism: "graph-device-object",
    directGraph: true,
    partnerRequired: false,
    description:
      "Microsoft Graph permits Intune or an approved MDM app for Windows to set isCompliant and isManaged on the Entra device object.",
    limitation:
      "Mattrax must be approved by Microsoft as an MDM app for Windows. The Graph update also needs Device.ReadWrite.All consent and an Entra-joined device id reported by the device.",
  },
  android: {
    platform: "android",
    mechanism: "partner-compliance-api",
    directGraph: false,
    partnerRequired: true,
    description:
      "Entra accepts an Android compliance result through Microsoft's Partner Compliance Management API.",
    limitation:
      "Microsoft's partner reporting API is only available to onboarded compliance partners. Until that onboarding exists, Mattrax can export the result for an operator bridge but cannot claim Conditional Access.",
  },
};

export const entraComplianceCapability = (
  platform: EntraCompliancePlatform,
): EntraComplianceCapability => ENTRA_COMPLIANCE_CAPABILITIES[platform];

export type EntraDeviceMappingStatus = "matched" | "candidate" | "unmatched";

export type EntraDeviceMappingMethod = "entra-device-id" | "serial" | "none";

export type EntraDeviceMapping = {
  readonly status: EntraDeviceMappingStatus;
  readonly method: EntraDeviceMappingMethod;
  /** Azure AD device id (the Entra device object's `deviceId`). */
  readonly entraDeviceId: string | null;
  /** Hardware serial, used by the partner/export path for server-side matching. */
  readonly serial: string | null;
};

/**
 * How Mattrax believes an Entra device can be matched.
 *
 * Windows reports `AADDeviceID`, which is the Entra device object's
 * `deviceId`; that is a direct match. Apple and Android MDM payloads do not
 * carry the Entra object id, so the serial is only a candidate for the
 * partner/export path to resolve.
 */
export const entraDeviceMapping = (device: {
  readonly proto?: string | null;
  readonly serial?: string | null;
  readonly entraDeviceId?: string | null;
}): EntraDeviceMapping => {
  const entraDeviceId = device.entraDeviceId?.trim() || null;
  const serial = device.serial?.trim() || null;

  if (device.proto === "win" && entraDeviceId)
    return { status: "matched", method: "entra-device-id", entraDeviceId, serial };

  if (serial) return { status: "candidate", method: "serial", entraDeviceId, serial };

  return { status: "unmatched", method: "none", entraDeviceId, serial };
};

const reason = (
  code: string,
  label: string,
  source: EntraComplianceReason["source"],
  severity: EntraComplianceReason["severity"],
): EntraComplianceReason => ({ code, label, source, severity });

const healthSeverity = (severity: DeviceHealthReason["severity"]) =>
  severity === "critical" ? "error" : severity;

const healthReasons = (health: DeviceHealth): ReadonlyArray<EntraComplianceReason> =>
  health.reasons.map((item: DeviceHealthReason) =>
    reason(`health.${item.code}`, item.label, "health", healthSeverity(item.severity)),
  );

const REASON_RANK: Record<EntraComplianceReason["severity"], number> = {
  info: 0,
  warning: 1,
  error: 2,
};

/** Keep one copy of each code at its most severe level. */
const dedupeReasons = (
  reasons: ReadonlyArray<EntraComplianceReason>,
): ReadonlyArray<EntraComplianceReason> => {
  const byCode = new Map<string, EntraComplianceReason>();

  for (const item of reasons) {
    const existing = byCode.get(item.code);

    if (!existing || REASON_RANK[item.severity] > REASON_RANK[existing.severity])
      byCode.set(item.code, item);
  }

  return [...byCode.values()];
};

const STATE_RANK: Record<EntraComplianceState, number> = {
  "not-applicable": 0,
  compliant: 1,
  unknown: 2,
  "non-compliant": 3,
};

/** The most severe state a set of rules produced. */
export const worstEntraComplianceState = (
  states: ReadonlyArray<EntraComplianceState>,
): EntraComplianceState =>
  states.reduce<EntraComplianceState>(
    (worst, state) => (STATE_RANK[state] > STATE_RANK[worst] ? state : worst),
    "not-applicable",
  );

export type EntraComplianceDeviceInput = {
  readonly proto?: string | null;
  readonly status?: string | null;
  readonly osVersion?: string | null;
  readonly osEdition?: string | null;
  readonly model?: string | null;
  readonly serial?: string | null;
  readonly entraDeviceId?: string | null;
};

/**
 * Inventory evidence a rule can evaluate. `null`/`undefined` means the device
 * has not reported it, which is not the same as a negative answer. The backend
 * fills this from the device row, its Apple row, attributes, applications and
 * policy scope; tests can pass it directly.
 */
export type EntraComplianceEvidence = {
  /** Apple supervision where a tenant attribute reports it, otherwise null. */
  readonly supervised?: boolean | null;
  /** Apple enrolment mode; `user` is BYOD and never supervised. */
  readonly appleEnrollmentMode?: "device" | "user" | null;
  /** An ADE device still held in Setup Assistant. */
  readonly awaitingConfiguration?: boolean | null;
  /** Platform disk-encryption evidence (FileVault, BitLocker or Android). */
  readonly encryption?: "enabled" | "disabled" | "unknown" | null;
  readonly passcodeSet?: boolean | null;
  readonly firewallEnabled?: boolean | null;
  /** Jailbreak/root evidence; `true` is a compromised device. */
  readonly compromised?: boolean | null;
  readonly daysSinceCheckIn?: number | null;
  readonly freeDiskGb?: number | null;
  readonly installedAppIds?: ReadonlyArray<string> | null;
  /** False when the device has never reported an application inventory. */
  readonly appInventoryReported?: boolean;
  readonly profileKinds?: ReadonlyArray<string> | null;
};

export type EntraComplianceRuleOutcome = {
  readonly id: EntraComplianceRuleId;
  readonly state: EntraComplianceState;
  /** Exactly one ordered explanation for the evaluation. */
  readonly reasons: ReadonlyArray<EntraComplianceReason>;
};

export type DeriveEntraComplianceInput = {
  readonly device: EntraComplianceDeviceInput;
  readonly health: DeviceHealth;
  readonly osCompliance?: OsComplianceInfo | null;
  readonly config: EntraComplianceConfig;
  readonly evidence?: EntraComplianceEvidence | null;
};

export type EntraComplianceResult = {
  /** The combined state with no grace applied. */
  readonly state: EntraComplianceState;
  readonly platform: EntraCompliancePlatform | null;
  /** Baseline reasons followed by rule reasons, in rule-list order. */
  readonly reasons: ReadonlyArray<EntraComplianceReason>;
  readonly mapping: EntraDeviceMapping;
  /** Enrollment/health state before the ordered rules are applied. */
  readonly baselineState: EntraComplianceState;
  readonly baselineReasons: ReadonlyArray<EntraComplianceReason>;
  readonly ruleOutcomes: ReadonlyArray<EntraComplianceRuleOutcome>;
};

/** The stable reason-code stem for each rule. */
const RULE_CODES: Readonly<Record<EntraComplianceRuleId, string>> = {
  managed: "managed",
  encryption: "encryption",
  passcode: "passcode",
  firewall: "firewall",
  jailbreak: "jailbreak",
  root: "root",
  staleCheckIn: "stale_check_in",
  diskSpace: "disk_space",
  requiredApp: "required_app",
  requiredProfile: "required_profile",
  osMinimum: "os_minimum",
};

const ruleOutcome = (
  id: EntraComplianceRuleId,
  state: EntraComplianceState,
  code: string,
  label: string,
  severity: EntraComplianceReason["severity"],
  source: EntraComplianceReason["source"] = "rule",
): EntraComplianceRuleOutcome => ({
  id,
  state,
  reasons: [reason(code, label, source, severity)],
});

const ruleNotApplicable = (
  rule: EntraComplianceRule,
  platform: EntraCompliancePlatform,
): EntraComplianceRuleOutcome =>
  ruleOutcome(
    rule.id,
    "not-applicable",
    `rule.${RULE_CODES[rule.id]}.not_applicable`,
    `${ENTRA_COMPLIANCE_RULE_LABELS[rule.id]} does not apply to ${platform}.`,
    "info",
  );

const ruleUnknown = (rule: EntraComplianceRule, detail: string): EntraComplianceRuleOutcome =>
  ruleOutcome(
    rule.id,
    "unknown",
    `rule.${RULE_CODES[rule.id]}.unknown`,
    `${ENTRA_COMPLIANCE_RULE_LABELS[rule.id]}: ${detail}`,
    "warning",
  );

const ruleCompliant = (rule: EntraComplianceRule, detail: string): EntraComplianceRuleOutcome =>
  ruleOutcome(
    rule.id,
    "compliant",
    `rule.${RULE_CODES[rule.id]}.ok`,
    detail,
    "info",
  );

const ruleFailed = (rule: EntraComplianceRule, detail: string): EntraComplianceRuleOutcome =>
  ruleOutcome(
    rule.id,
    "non-compliant",
    `rule.${RULE_CODES[rule.id]}.failed`,
    detail,
    "error",
  );

const normaliseIdentifier = (value: string | null | undefined): string =>
  value?.trim().toLowerCase() ?? "";

/**
 * Evaluate one ordered rule against a device's evidence.
 *
 * Platform rules are strict about applicability: FileVault cannot fail a
 * Windows device, and a passcode cannot fail a Mac. Where a platform applies
 * but the evidence is missing, the result is `unknown` rather than a pass.
 */
export const evaluateEntraComplianceRule = (input: {
  readonly rule: EntraComplianceRule;
  readonly platform: EntraCompliancePlatform;
  readonly device: EntraComplianceDeviceInput;
  readonly evidence: EntraComplianceEvidence;
  readonly osCompliance?: OsComplianceInfo | null;
}): EntraComplianceRuleOutcome => {
  const { rule, platform, device, evidence } = input;

  switch (rule.id) {
    case "managed": {
      if (device.status?.trim() !== "enrolled")
        return ruleFailed(rule, "The device is not enrolled in Mattrax.");

      if (evidence.appleEnrollmentMode === "user")
        return ruleFailed(
          rule,
          "The device is an Apple User Enrollment (BYOD) device, which is not supervised.",
        );

      if (evidence.awaitingConfiguration === true)
        return ruleFailed(rule, "The ADE device is still held in Setup Assistant.");

      if (evidence.supervised === false)
        return ruleFailed(rule, "The Apple device is not supervised.");

      return ruleCompliant(rule, "The device is enrolled and managed.");
    }
    case "encryption": {
      if (platform !== "macos" && platform !== "windows" && platform !== "android")
        return ruleNotApplicable(rule, platform);

      if (evidence.encryption == null || evidence.encryption === "unknown")
        return ruleUnknown(rule, "No disk-encryption evidence has been reported.");

      return evidence.encryption === "enabled"
        ? ruleCompliant(rule, "Disk encryption is enabled.")
        : ruleFailed(rule, "Disk encryption is not enabled.");
    }
    case "passcode": {
      if (platform !== "ios" && platform !== "ipados" && platform !== "android")
        return ruleNotApplicable(rule, platform);

      if (evidence.passcodeSet == null)
        return ruleUnknown(rule, "The device has not reported whether a passcode is set.");

      return evidence.passcodeSet
        ? ruleCompliant(rule, "A device passcode or PIN is set.")
        : ruleFailed(rule, "The device has no passcode or PIN.");
    }
    case "firewall": {
      if (platform !== "macos" && platform !== "windows") return ruleNotApplicable(rule, platform);

      if (evidence.firewallEnabled == null)
        return ruleUnknown(rule, "The device has not reported its firewall state.");

      return evidence.firewallEnabled
        ? ruleCompliant(rule, "The platform firewall is enabled.")
        : ruleFailed(rule, "The platform firewall is disabled.");
    }
    case "jailbreak": {
      if (platform !== "ios" && platform !== "ipados") return ruleNotApplicable(rule, platform);

      if (evidence.compromised == null)
        return ruleUnknown(rule, "No jailbreak evidence has been reported.");

      return evidence.compromised
        ? ruleFailed(rule, "The device reports jailbreak evidence.")
        : ruleCompliant(rule, "No jailbreak evidence has been reported.");
    }
    case "root": {
      if (platform !== "android") return ruleNotApplicable(rule, platform);

      if (evidence.compromised == null)
        return ruleUnknown(rule, "No root evidence has been reported.");

      return evidence.compromised
        ? ruleFailed(rule, "The device reports root evidence.")
        : ruleCompliant(rule, "No root evidence has been reported.");
    }
    case "staleCheckIn": {
      const days =
        rule.threshold ?? entraComplianceRuleDefaultThreshold("staleCheckIn") ?? 7;

      if (evidence.daysSinceCheckIn == null)
        return ruleUnknown(rule, "The device has never checked in.");

      return evidence.daysSinceCheckIn > days
        ? ruleFailed(rule, `The device last checked in ${Math.floor(evidence.daysSinceCheckIn)} days ago (limit ${days}).`)
        : ruleCompliant(rule, `The device checked in within ${days} days.`);
    }
    case "diskSpace": {
      const minimum = rule.threshold ?? entraComplianceRuleDefaultThreshold("diskSpace") ?? 10;

      if (evidence.freeDiskGb == null)
        return ruleUnknown(rule, "The device has not reported its disk capacity.");

      return evidence.freeDiskGb < minimum
        ? ruleFailed(rule, `Only ${evidence.freeDiskGb.toFixed(1)} GB is free (minimum ${minimum} GB).`)
        : ruleCompliant(rule, `${evidence.freeDiskGb.toFixed(1)} GB is free.`);
    }
    case "requiredApp": {
      const target = normaliseIdentifier(rule.target);

      if (!target) return ruleUnknown(rule, "No bundle or package id is configured.");
      if (evidence.appInventoryReported === false || evidence.installedAppIds == null)
        return ruleUnknown(rule, "The device has not reported an application inventory.");

      return evidence.installedAppIds.some((id) => normaliseIdentifier(id) === target)
        ? ruleCompliant(rule, `${rule.target?.trim()} is installed.`)
        : ruleFailed(rule, `${rule.target?.trim()} is not installed.`);
    }
    case "requiredProfile": {
      const target = normaliseIdentifier(rule.target);

      if (!target) return ruleUnknown(rule, "No configuration kind is configured.");
      if (evidence.profileKinds == null)
        return ruleUnknown(rule, "The device's policy scope could not be resolved.");

      return evidence.profileKinds.some((kind) => normaliseIdentifier(kind) === target)
        ? ruleCompliant(rule, `Configuration ${rule.target?.trim()} is assigned.`)
        : ruleFailed(rule, `Configuration ${rule.target?.trim()} is not assigned.`);
    }
    case "osMinimum": {
      const osCompliance = input.osCompliance;

      if (!osCompliance || osCompliance.minimumVersion === null)
        return ruleNotApplicable(rule, platform);

      if (osCompliance.status === "below-minimum")
        return ruleOutcome(
          rule.id,
          "non-compliant",
          "os.below_minimum",
          `${platform} ${osCompliance.currentVersion ?? "unknown"} is below the required ${osCompliance.minimumVersion ?? "minimum"}.`,
          "error",
          "os-policy",
        );

      if (
        osCompliance.status === "unknown" &&
        (osCompliance.reason === "version_unknown" ||
          osCompliance.reason === "comparison_failed" ||
          osCompliance.reason === "version_not_in_feed")
      )
        return ruleOutcome(
          rule.id,
          "unknown",
          `os.${osCompliance.reason}`,
          "The tenant OS minimum could not be evaluated for this device.",
          "warning",
          "os-policy",
        );

      return ruleOutcome(
        rule.id,
        "compliant",
        osCompliance.status === "update-available" ? `os.${osCompliance.reason}` : "os.compliant",
        osCompliance.status === "update-available"
          ? "An OS update is available or deferred; it does not change compliance."
          : "The device meets the tenant OS minimum.",
        "info",
        "os-policy",
      );
    }
  }
};

/** Rules that actually run: enabled, and consistent with the legacy OS toggle. */
export const effectiveEntraComplianceRules = (
  config: EntraComplianceConfig,
): ReadonlyArray<EntraComplianceRule> =>
  config.rules.filter(
    (rule) => rule.enabled && (rule.id !== "osMinimum" || config.includeOsPolicy),
  );

/**
 * Derive one device's Entra compliance result.
 *
 * Precedence: a platform the tenant did not enable (or Mattrax cannot report)
 * is not-applicable, and an enrolling device is not-applicable. An
 * unenrolled/unenrolling device and a failing health level are baseline
 * non-compliance. The ordered rules then run in list order and can only make
 * the result worse; missing evidence is unknown unless the tenant opts into
 * treating it as non-compliant.
 *
 * Every reason is attached so the Entra/export payload explains *why* rather
 * than sending a bare state.
 */
export const deriveEntraCompliance = (input: DeriveEntraComplianceInput): EntraComplianceResult => {
  const platform = osPolicyPlatformForDevice(input.device) as EntraCompliancePlatform | null;
  const mapping = entraDeviceMapping(input.device);

  if (!platform)
    return {
      state: "not-applicable",
      baselineState: "not-applicable",
      platform: null,
      mapping,
      baselineReasons: [
        reason(
          "capability.unknown_platform",
          "Mattrax does not know which Entra compliance platform this device belongs to.",
          "capability",
          "info",
        ),
      ],
      reasons: [
        reason(
          "capability.unknown_platform",
          "Mattrax does not know which Entra compliance platform this device belongs to.",
          "capability",
          "info",
        ),
      ],
      ruleOutcomes: [],
    };

  if (!input.config.platforms.includes(platform))
    return {
      state: "not-applicable",
      baselineState: "not-applicable",
      platform,
      mapping,
      baselineReasons: [
        reason(
          `capability.platform_disabled.${platform}`,
          `Reporting is disabled for ${platform} in this tenant.`,
          "capability",
          "info",
        ),
      ],
      reasons: [
        reason(
          `capability.platform_disabled.${platform}`,
          `Reporting is disabled for ${platform} in this tenant.`,
          "capability",
          "info",
        ),
      ],
      ruleOutcomes: [],
    };

  const status = input.device.status?.trim();

  if (status === "enrolling")
    return {
      state: "not-applicable",
      baselineState: "not-applicable",
      platform,
      mapping,
      baselineReasons: [
        reason(
          "management.enrolling",
          "The device is still enrolling, so it is not yet a managed Entra device.",
          "management",
          "info",
        ),
      ],
      reasons: [
        reason(
          "management.enrolling",
          "The device is still enrolling, so it is not yet a managed Entra device.",
          "management",
          "info",
        ),
      ],
      ruleOutcomes: [],
    };

  const baselineReasons: EntraComplianceReason[] = [];

  if (status === "unenrolled" || status === "unenrolling") {
    baselineReasons.push(
      reason(
        `management.${status}`,
        status === "unenrolled" ? "The device is unenrolled." : "The device is being unenrolled.",
        "management",
        status === "unenrolled" ? "error" : "warning",
      ),
    );
  } else if (status !== "enrolled") {
    return {
      state: "unknown",
      baselineState: "unknown",
      platform,
      mapping,
      baselineReasons: [
        reason(
          "management.status_unknown",
          "The device's enrollment status is unknown.",
          "management",
          "warning",
        ),
      ],
      reasons: [
        reason(
          "management.status_unknown",
          "The device's enrollment status is unknown.",
          "management",
          "warning",
        ),
      ],
      ruleOutcomes: [],
    };
  }

  const healthCompliant = input.config.compliantHealthLevels.includes(input.health.level);

  if (!healthCompliant) {
    baselineReasons.push(
      reason(
        `health.${input.health.level}`,
        input.health.level === "unknown"
          ? "Mattrax has not received enough evidence to evaluate this device."
          : input.health.level === "healthy"
            ? "The tenant does not treat healthy devices as compliant."
            : `Device health is ${input.health.level}.`,
        "health",
        input.health.level === "unknown"
          ? input.config.unknownIsNonCompliant
            ? "error"
            : "warning"
          : input.health.level === "healthy"
            ? "info"
            : "error",
      ),
      ...healthReasons(input.health),
    );
  } else {
    baselineReasons.push(
      reason(
        "health.healthy",
        input.health.level === "healthy"
          ? "Device health is healthy."
          : `Device health is ${input.health.level}, which this tenant treats as compliant.`,
        "health",
        "info",
      ),
    );
  }

  const baselineState: EntraComplianceState = baselineReasons.some(
    (item) => item.severity === "error",
  )
    ? "non-compliant"
    : input.health.level === "unknown" && !input.config.unknownIsNonCompliant
      ? "unknown"
      : baselineReasons.some(
            (item) => item.severity === "warning" && item.code.startsWith("management."),
          )
        ? "unknown"
        : "compliant";

  const evidence = input.evidence ?? {};
  const ruleOutcomes = effectiveEntraComplianceRules(input.config).map((rule) =>
    evaluateEntraComplianceRule({
      rule,
      platform,
      device: input.device,
      evidence,
      osCompliance: input.osCompliance,
    }),
  );
  const reasons = [
    ...baselineReasons,
    ...ruleOutcomes.flatMap((outcome) => outcome.reasons),
  ];

  const unknownEvidence =
    (!healthCompliant && input.health.level === "unknown") ||
    ruleOutcomes.some((outcome) => outcome.state === "unknown");
  const combined = worstEntraComplianceState([baselineState, ...ruleOutcomes.map((o) => o.state)]);
  const state =
    combined === "unknown" && input.config.unknownIsNonCompliant ? "non-compliant" : combined;

  if (unknownEvidence && input.config.unknownIsNonCompliant)
    reasons.push(
      reason(
        "capability.unknown_evidence",
        "The tenant treats missing evidence as non-compliant.",
        "capability",
        state === "non-compliant" ? "error" : "warning",
      ),
    );

  return {
    state,
    platform,
    mapping,
    reasons: dedupeReasons(reasons),
    baselineState,
    baselineReasons: dedupeReasons(baselineReasons),
    ruleOutcomes,
  };
};
/**
 * Apply the tenant grace period to a derived result.
 *
 * `nonCompliantSince` is persisted: the first run that sees a non-compliant
 * result returns a grace state (compliant) and starts the clock; later runs
 * keep reporting compliant until the window closes. A device that recovers
 * clears the clock, so a second failure gets a fresh window. With a zero grace
 * period the raw state is reported immediately.
 */
export type EntraComplianceGrace = {
  readonly state: EntraComplianceState;
  readonly nonCompliantSince: Date | null;
};

export const applyEntraComplianceGrace = (input: {
  readonly state: EntraComplianceState;
  readonly nonCompliantSince: Date | null;
  readonly now: Date;
  readonly gracePeriodMinutes: number;
}): EntraComplianceGrace => {
  if (input.state !== "non-compliant") return { state: input.state, nonCompliantSince: null };

  const since = input.nonCompliantSince ?? input.now;
  const graceMs = Math.max(0, input.gracePeriodMinutes) * 60_000;

  if (graceMs <= 0) return { state: "non-compliant", nonCompliantSince: since };

  return {
    state: input.now.getTime() < since.getTime() + graceMs ? "compliant" : "non-compliant",
    nonCompliantSince: since,
  };
};


export type EntraComplianceRuleGrace = {
  readonly state: EntraComplianceState;
  /** Baseline reasons then rule reasons with any grace window reflected. */
  readonly reasons: ReadonlyArray<EntraComplianceReason>;
  readonly nonCompliantSince: Date | null;
  /** First failing/unknown instant per rule id, persisted with the journal. */
  readonly ruleNonCompliantSince: Readonly<Record<string, string>>;
};

const parseGraceDate = (value: string | null | undefined): Date | null => {
  if (!value) return null;

  const date = new Date(value);

  return Number.isNaN(date.getTime()) ? null : date;
};

/**
 * Apply grace after the ordered rules have run.
 *
 * Each rule owns its clock in `ruleNonCompliantSince`, so one passing rule
 * cannot reset another's window and a rule added later starts its own. The
 * per-rule `graceMinutes` overrides the tenant-wide grace when non-zero; a
 * zero rule inherits the tenant value, keeping the previous single-grace
 * behaviour for configurations that predate the rule list.
 */
export const applyEntraComplianceRuleGrace = (input: {
  readonly result: Pick<
    EntraComplianceResult,
    "state" | "baselineState" | "baselineReasons" | "ruleOutcomes"
  >;
  readonly config: EntraComplianceConfig;
  readonly nonCompliantSince: Date | null;
  readonly ruleNonCompliantSince?: Readonly<Record<string, string>> | null;
  readonly now: Date;
}): EntraComplianceRuleGrace => {
  const baseline = applyEntraComplianceGrace({
    state: input.result.baselineState,
    nonCompliantSince: input.nonCompliantSince,
    now: input.now,
    gracePeriodMinutes: input.config.gracePeriodMinutes,
  });
  const rulesById = new Map(input.config.rules.map((rule) => [rule.id, rule] as const));
  const previous = input.ruleNonCompliantSince ?? {};
  const next: Record<string, string> = {};
  const states: EntraComplianceState[] = [baseline.state];
  const ruleReasons: EntraComplianceReason[] = [];

  for (const outcome of input.result.ruleOutcomes) {
    const rule = rulesById.get(outcome.id);
    const graceMinutes =
      rule && rule.graceMinutes > 0 ? rule.graceMinutes : input.config.gracePeriodMinutes;
    const countsAsFailure =
      outcome.state === "non-compliant" ||
      (outcome.state === "unknown" && input.config.unknownIsNonCompliant);

    if (!countsAsFailure) {
      ruleReasons.push(...outcome.reasons);
      continue;
    }

    const since = parseGraceDate(previous[outcome.id]) ?? input.now;
    const graceMs = Math.max(0, graceMinutes) * 60_000;
    const inGrace = graceMs > 0 && input.now.getTime() < since.getTime() + graceMs;
    const graceUntil = new Date(since.getTime() + graceMs).toISOString();

    // The clock survives while the rule still fails; it is dropped entirely
    // once the rule passes, so a later regression gets a fresh window.
    next[outcome.id] = since.toISOString();

    if (outcome.state === "unknown") {
      states.push(inGrace ? "unknown" : "non-compliant");
      ruleReasons.push(
        ...outcome.reasons.map((item) =>
          inGrace
            ? { ...item, graceUntil }
            : { ...item, severity: "error" as const },
        ),
      );
      continue;
    }

    states.push(inGrace ? "compliant" : "non-compliant");
    ruleReasons.push(
      ...outcome.reasons.map((item) =>
        inGrace ? { ...item, severity: "warning" as const, graceUntil } : item,
      ),
    );
  }

  const state = worstEntraComplianceState(states);
  const unknownEvidence =
    input.result.baselineReasons.some((item) => item.code === "health.unknown") ||
    input.result.ruleOutcomes.some((outcome) => outcome.state === "unknown");

  return {
    state,
    reasons: dedupeReasons([
      ...input.result.baselineReasons,
      ...ruleReasons,
      ...(unknownEvidence && input.config.unknownIsNonCompliant
        ? [
            reason(
              "capability.unknown_evidence",
              "The tenant treats missing evidence as non-compliant.",
              "capability",
              state === "non-compliant" ? "error" : "warning",
            ),
          ]
        : []),
    ]),
    nonCompliantSince: baseline.nonCompliantSince,
    ruleNonCompliantSince: next,
  };
};

/** Only a state change is reported; reason-only changes stay in the audit trail. */
export const entraComplianceStateChanged = (
  previous: EntraComplianceState | null,
  next: EntraComplianceState,
): boolean => previous !== next;

/** A stable reason fingerprint for storing/debugging a result. */
export const entraComplianceReasonFingerprint = (
  reasons: ReadonlyArray<EntraComplianceReason>,
): string =>
  reasons
    .map((item) => item.code)
    .sort()
    .join("|");

/** The payload an export/bridge receives. It is also the preview shape. */
export type EntraComplianceReport = {
  readonly schemaVersion: 1;
  readonly generatedAt: string;
  readonly device: {
    readonly id: string;
    readonly name: string;
    readonly platform: EntraCompliancePlatform;
    readonly serial: string | null;
    readonly osVersion: string | null;
    readonly osBuild: string | null;
    readonly model: string | null;
    readonly managementState: "managed";
  };
  readonly mapping: EntraDeviceMapping;
  readonly compliance: {
    readonly state: EntraComplianceState;
    /** The state before the tenant grace period, for an operator understanding. */
    readonly evaluatedState: EntraComplianceState;
    readonly reasons: ReadonlyArray<EntraComplianceReason>;
    readonly observedAt: string;
  };
};

export const buildEntraComplianceReport = (input: {
  readonly device: {
    readonly id: string;
    readonly name: string;
    readonly serial?: string | null;
    readonly osVersion?: string | null;
    readonly osBuild?: string | null;
    readonly model?: string | null;
  };
  readonly platform: EntraCompliancePlatform;
  readonly mapping: EntraDeviceMapping;
  readonly evaluatedState: EntraComplianceState;
  readonly state: EntraComplianceState;
  readonly reasons: ReadonlyArray<EntraComplianceReason>;
  readonly now: Date;
}): EntraComplianceReport => ({
  schemaVersion: 1,
  generatedAt: input.now.toISOString(),
  device: {
    id: input.device.id,
    name: input.device.name,
    platform: input.platform,
    serial: input.device.serial?.trim() || null,
    osVersion: input.device.osVersion?.trim() || null,
    osBuild: input.device.osBuild?.trim() || null,
    model: input.device.model?.trim() || null,
    managementState: "managed",
  },
  mapping: input.mapping,
  compliance: {
    state: input.state,
    evaluatedState: input.evaluatedState,
    reasons: input.reasons,
    observedAt: input.now.toISOString(),
  },
});

export const EntraComplianceCounts = Schema.Struct({
  total: Schema.Number,
  compliant: Schema.Number,
  nonCompliant: Schema.Number,
  unknown: Schema.Number,
  notApplicable: Schema.Number,
});

export type EntraComplianceCounts = typeof EntraComplianceCounts.Type;

export const EntraComplianceCapabilitySchema = Schema.Struct({
  platform: EntraCompliancePlatform,
  mechanism: Schema.Literals(["graph-device-object", "partner-compliance-api"]),
  directGraph: Schema.Boolean,
  partnerRequired: Schema.Boolean,
  description: Schema.String,
  limitation: Schema.String,
});

export const EntraComplianceMappingSchema = Schema.Struct({
  status: Schema.Literals(["matched", "candidate", "unmatched"]),
  method: Schema.Literals(["entra-device-id", "serial", "none"]),
  entraDeviceId: Schema.NullOr(Schema.String),
  serial: Schema.NullOr(Schema.String),
});

export const EntraComplianceDeviceStatus = Schema.Struct({
  deviceId: Schema.String,
  name: Schema.String,
  platform: Schema.NullOr(EntraCompliancePlatform),
  /** The evaluated state before the tenant grace period. */
  state: EntraComplianceState,
  /** The state that would be (or was) reported. */
  reportedState: EntraComplianceState,
  /** Per-rule result in the tenant's configured order. */
  ruleStates: Schema.Array(
    Schema.Struct({
      id: EntraComplianceRuleId,
      state: EntraComplianceState,
    }),
  ),
  reasons: Schema.Array(EntraComplianceReason),
  mapping: EntraComplianceMappingSchema,
  lastState: Schema.NullOr(EntraComplianceState),
  lastReportedAt: Schema.NullOr(Schema.String),
  lastError: Schema.NullOr(Schema.String),
  /** Set when this device could not be evaluated at all. */
  error: Schema.NullOr(Schema.String),
  nextAttemptAt: Schema.NullOr(Schema.String),
});

export type EntraComplianceDeviceStatus = typeof EntraComplianceDeviceStatus.Type;

export const EntraComplianceStatusResponse = Schema.Struct({
  /** Graph credentials are present in this deployment. */
  graphConfigured: Schema.Boolean,
  /** The tenant has linked an Entra tenant id through SSO. */
  entraLinked: Schema.Boolean,
  azureTenantId: Schema.NullOr(Schema.String),
  enabled: Schema.Boolean,
  platforms: Schema.Array(EntraCompliancePlatform),
  compliantHealthLevels: Schema.Array(Schema.String),
  includeOsPolicy: Schema.Boolean,
  unknownIsNonCompliant: Schema.Boolean,
  gracePeriodMinutes: Schema.Number,
  rules: Schema.Array(EntraComplianceRule),
  reportWebhook: Schema.Boolean,
  reportWindowsGraph: Schema.Boolean,
  windowsGraphAcknowledged: Schema.Boolean,
  syncIntervalMinutes: Schema.Number,
  nextSyncAt: Schema.NullOr(Schema.String),
  lastRunAt: Schema.NullOr(Schema.String),
  lastError: Schema.NullOr(Schema.String),
  /** Changes on every saved configuration; the UI uses it to reset its draft once. */
  updatedAt: Schema.NullOr(Schema.String),
  counts: EntraComplianceCounts,
  /** The counts cover only the evaluated page, not the whole fleet. */
  truncated: Schema.Boolean,
  capabilities: Schema.Array(EntraComplianceCapabilitySchema),
});

export type EntraComplianceStatusResponse = typeof EntraComplianceStatusResponse.Type;

export const EntraCompliancePreviewResponse = Schema.Struct({
  generatedAt: Schema.String,
  truncated: Schema.Boolean,
  devices: Schema.Array(EntraComplianceDeviceStatus),
});

export type EntraCompliancePreviewResponse = typeof EntraCompliancePreviewResponse.Type;

export const EntraComplianceSyncResult = Schema.Struct({
  status: Schema.Literal("ok"),
  evaluated: Schema.Number,
  changed: Schema.Number,
  reported: Schema.Number,
  failed: Schema.Number,
  skipped: Schema.Number,
});

export type EntraComplianceSyncResult = typeof EntraComplianceSyncResult.Type;
