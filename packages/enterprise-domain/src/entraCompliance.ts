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
] as const;

export const EntraComplianceReason = Schema.Struct({
  /** Stable code such as `health.filevault_disabled` or `os.below_minimum`. */
  code: Schema.String,
  /** Short operator-facing explanation; wording may change without breaking filters. */
  label: Schema.String,
  source: Schema.Literals(ENTRA_COMPLIANCE_REASON_SOURCES),
  severity: Schema.Literals(["info", "warning", "error"]),
});

export type EntraComplianceReason = typeof EntraComplianceReason.Type;

/**
 * Tenant mapping from Mattrax evidence to an Entra compliance state.
 *
 * `compliantHealthLevels` is the policy statement: a device whose derived
 * health is in this list is compliant unless the OS-policy rule says otherwise.
 * `includeOsPolicy` folds the tenant's configured minimum-version rule in.
 * Unknown evidence is not treated as compliant by default.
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
  /** Publish transitions to subscribed tenant webhooks for an operator bridge. */
  reportWebhook: Schema.Boolean,
  /** Update Windows Entra device objects through Graph. */
  reportWindowsGraph: Schema.Boolean,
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
  reportWebhook: true,
  reportWindowsGraph: true,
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
  reportWebhook: Schema.optional(Schema.Boolean),
  reportWindowsGraph: Schema.optional(Schema.Boolean),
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

/**
 * Clamp one PATCH onto an existing config. Unknown/duplicate platform and
 * health values are removed rather than silently producing a policy the
 * operator did not ask for.
 */
export const mergeEntraComplianceConfig = (
  current: EntraComplianceConfig,
  patch: PatchEntraComplianceRequest,
): EntraComplianceConfig => {
  const clamp = (value: number | undefined, fallback: number, maximum: number) => {
    if (value === undefined) return fallback;
    if (!Number.isFinite(value)) return fallback;

    return Math.min(Math.max(Math.trunc(value), 0), maximum);
  };

  return {
    enabled: patch.enabled ?? current.enabled,
    platforms: unique(patch.platforms ?? current.platforms),
    compliantHealthLevels: unique(patch.compliantHealthLevels ?? current.compliantHealthLevels),
    includeOsPolicy: patch.includeOsPolicy ?? current.includeOsPolicy,
    unknownIsNonCompliant: patch.unknownIsNonCompliant ?? current.unknownIsNonCompliant,
    gracePeriodMinutes: clamp(
      patch.gracePeriodMinutes,
      current.gracePeriodMinutes,
      MAX_ENTRA_COMPLIANCE_GRACE_MINUTES,
    ),
    reportWebhook: patch.reportWebhook ?? current.reportWebhook,
    reportWindowsGraph: patch.reportWindowsGraph ?? current.reportWindowsGraph,
    syncIntervalMinutes: clamp(
      patch.syncIntervalMinutes,
      current.syncIntervalMinutes,
      MAX_ENTRA_COMPLIANCE_SYNC_INTERVAL_MINUTES,
    ),
  };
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

export type DeriveEntraComplianceInput = {
  readonly device: EntraComplianceDeviceInput;
  readonly health: DeviceHealth;
  readonly osCompliance?: OsComplianceInfo | null;
  readonly config: EntraComplianceConfig;
};

export type EntraComplianceResult = {
  readonly state: EntraComplianceState;
  readonly platform: EntraCompliancePlatform | null;
  readonly reasons: ReadonlyArray<EntraComplianceReason>;
  readonly mapping: EntraDeviceMapping;
};

/**
 * Derive one device's Entra compliance result.
 *
 * Precedence: an unenrolled/unenrolling device is non-compliant even if its
 * last inventory looked healthy; a platform the tenant did not enable (or
 * Mattrax cannot report) is not-applicable; a failing health or OS rule is
 * non-compliant;
 * missing evidence is unknown unless the tenant explicitly wants it blocked;
 * otherwise the device is compliant.
 *
 * Health reasons are attached to a non-compliant result so the Entra/export
 * payload explains *why* rather than sending a bare state.
 */
export const deriveEntraCompliance = (input: DeriveEntraComplianceInput): EntraComplianceResult => {
  const platform = osPolicyPlatformForDevice(input.device) as EntraCompliancePlatform | null;
  const mapping = entraDeviceMapping(input.device);

  if (!platform)
    return {
      state: "not-applicable",
      platform: null,
      mapping,
      reasons: [
        reason(
          "capability.unknown_platform",
          "Mattrax does not know which Entra compliance platform this device belongs to.",
          "capability",
          "info",
        ),
      ],
    };

  if (!input.config.platforms.includes(platform))
    return {
      state: "not-applicable",
      platform,
      mapping,
      reasons: [
        reason(
          `capability.platform_disabled.${platform}`,
          `Reporting is disabled for ${platform} in this tenant.`,
          "capability",
          "info",
        ),
      ],
    };

  const status = input.device.status?.trim();
  const reasons: EntraComplianceReason[] = [];

  if (status === "enrolling")
    return {
      state: "not-applicable",
      platform,
      mapping,
      reasons: [
        reason(
          "management.enrolling",
          "The device is still enrolling, so it is not yet a managed Entra device.",
          "management",
          "info",
        ),
      ],
    };

  if (status === "unenrolled" || status === "unenrolling") {
    reasons.push(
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
      platform,
      mapping,
      reasons: [
        reason(
          "management.status_unknown",
          "The device's enrollment status is unknown.",
          "management",
          "warning",
        ),
      ],
    };
  }

  const healthCompliant = input.config.compliantHealthLevels.includes(input.health.level);

  if (!healthCompliant) {
    reasons.push(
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
    reasons.push(reason("health.healthy", "Device health is healthy.", "health", "info"));
  }

  if (input.config.includeOsPolicy && input.osCompliance) {
    if (input.osCompliance.status === "below-minimum")
      reasons.push(
        reason(
          "os.below_minimum",
          `${platform} ${input.osCompliance.currentVersion ?? "unknown"} is below the required ${input.osCompliance.minimumVersion ?? "minimum"}.`,
          "os-policy",
          "error",
        ),
      );
    else if (
      input.osCompliance.status === "unknown" &&
      input.osCompliance.minimumVersion !== null &&
      (input.osCompliance.reason === "version_unknown" ||
        input.osCompliance.reason === "comparison_failed" ||
        input.osCompliance.reason === "version_not_in_feed")
    )
      reasons.push(
        reason(
          `os.${input.osCompliance.reason}`,
          "The tenant OS minimum could not be evaluated for this device.",
          "os-policy",
          "warning",
        ),
      );
    else if (input.osCompliance.status === "update-available")
      reasons.push(
        reason(
          `os.${input.osCompliance.reason}`,
          "An OS update is available or deferred; it does not change compliance.",
          "os-policy",
          "info",
        ),
      );
  }

  const failing = reasons.some((item) => item.severity === "error");
  const unknown =
    input.health.level === "unknown" && !input.config.unknownIsNonCompliant
      ? true
      : reasons.some(
          (item) =>
            item.source !== "health" && item.severity === "warning" && item.code.startsWith("os."),
        );

  const state: EntraComplianceState = failing ? "non-compliant" : unknown ? "unknown" : "compliant";

  if (
    state === "non-compliant" &&
    input.health.level === "unknown" &&
    input.config.unknownIsNonCompliant
  )
    reasons.push(
      reason(
        "capability.unknown_evidence",
        "The tenant treats missing evidence as non-compliant.",
        "capability",
        "error",
      ),
    );

  return { state, platform, mapping, reasons: dedupeReasons(reasons) };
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
  reasons: Schema.Array(EntraComplianceReason),
  mapping: EntraComplianceMappingSchema,
  lastState: Schema.NullOr(EntraComplianceState),
  lastReportedAt: Schema.NullOr(Schema.String),
  lastError: Schema.NullOr(Schema.String),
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
  reportWebhook: Schema.Boolean,
  reportWindowsGraph: Schema.Boolean,
  syncIntervalMinutes: Schema.Number,
  nextSyncAt: Schema.NullOr(Schema.String),
  lastRunAt: Schema.NullOr(Schema.String),
  lastError: Schema.NullOr(Schema.String),
  counts: EntraComplianceCounts,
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
