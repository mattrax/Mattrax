/**
 * Tenant OS update policy and per-device compliance.
 *
 * The product already knows which macOS release Apple published (the SOFA feed
 * in `softwareUpdates.ts`). This module adds the operator's own rule: for each
 * platform family they may set a minimum version, whether that minimum is
 * merely reported (`warn`) or acted on (`enforce`), and a deferral window that
 * gives devices time to update before they are counted as non-compliant.
 *
 * Three properties drive the design:
 *
 * - **Version comparison is shared.** Both the minimum check and the SOFA
 *   comparison use `compareVersionStrings`, so `14.10` is newer than `14.9`
 *   everywhere in the product.
 * - **Unknown is never compliant.** A device with no reported version, an
 *   unparseable version, or a macOS device the feed could not evaluate is
 *   `unknown`. Only a positive comparison makes a device compliant.
 * - **Enforcement honesty.** Windows and Android have no MDM setting that
 *   enforces a minimum OS version. Their capabilities say so, and the
 *   compliance result distinguishes "meets the minimum we can check" from "we
 *   know this is the latest release". macOS update knowledge comes from SOFA;
 *   Windows and Android update knowledge is explicitly unknown.
 *
 * Apple families are split into macOS, iOS and iPadOS rules because their
 * version numbers and release cadence differ. An enforcing Apple rule is
 * delivered as Apple's DDM software-update enforcement declaration
 * (`com.apple.configuration.softwareupdate.enforcement.specific`). Apple only
 * defines that declaration for supervised macOS 14+, iOS/iPadOS 17+, tvOS 18.4+
 * and visionOS 26+; Mattrax does not manage tvOS, watchOS or visionOS updates,
 * which are reported as explicitly unsupported rather than silently unknown.
 * Where the declaration is unavailable (older iOS/iPadOS or legacy delivery),
 * the device needs the `ScheduleOSUpdate` command, which is explicit in the
 * capability table and the UI.
 */

import { Option, Schema } from "effect";
import { isMacOsDevice } from "./deviceHealth.js";
import { compareVersionStrings } from "./deviceQuery.js";
import { deriveSoftwareUpdate, SoftwareUpdateFeedInfo } from "./softwareUpdates.js";
import type { MacOsUpdateCatalog } from "./softwareUpdates.js";

/**
 * The platform families a tenant policy can target.
 *
 * Apple devices are split at the family boundary: iOS, iPadOS, tvOS, watchOS
 * and visionOS do not share macOS's version numbering or its update feed, so a
 * single "Apple minimum" would compare unrelated versions. macOS, iOS and
 * iPadOS each get their own rule; tvOS, watchOS and visionOS are explicitly
 * unsupported (see `APPLE_UNSUPPORTED_OS_POLICY_FAMILIES`).
 */
export const OS_POLICY_PLATFORMS = ["macos", "ios", "ipados", "windows", "android"] as const;

/** The Apple families a tenant policy can target. */
export const APPLE_OS_POLICY_PLATFORMS = ["macos", "ios", "ipados"] as const;

export type AppleOsPolicyPlatform = (typeof APPLE_OS_POLICY_PLATFORMS)[number];

export const OsPolicyPlatform = Schema.Literals(OS_POLICY_PLATFORMS);

export type OsPolicyPlatform = typeof OsPolicyPlatform.Type;

/**
 * `warn` reports non-compliance without changing any device. `enforce` also
 * applies the platform's remediation (see `OS_POLICY_CAPABILITIES`).
 */
export const OS_ENFORCEMENT_MODES = ["off", "warn", "enforce"] as const;

export const OsEnforcementMode = Schema.Literals(OS_ENFORCEMENT_MODES);

export type OsEnforcementMode = typeof OsEnforcementMode.Type;

export const OS_COMPLIANCE_STATUSES = [
  "compliant",
  "update-available",
  "below-minimum",
  "unknown",
] as const;

export const OsComplianceStatus = Schema.Literals(OS_COMPLIANCE_STATUSES);

export type OsComplianceStatus = typeof OsComplianceStatus.Type;

/**
 * Stable reason codes. The UI explains a status from these, so wording can
 * change without changing counts, filters or tests.
 */
export const OS_COMPLIANCE_REASONS = [
  "up_to_date",
  "up_to_date_minimum_only",
  "update_available",
  "ddm_update_pending",
  "below_minimum",
  "deferral_active",
  "policy_off",
  "policy_not_configured",
  "platform_not_covered",
  "platform_unsupported",
  "version_unknown",
  "version_not_in_feed",
  "comparison_failed",
  "feed_unavailable",
  "feed_disabled",
] as const;

export const OsComplianceReason = Schema.Literals(OS_COMPLIANCE_REASONS);

export type OsComplianceReason = typeof OsComplianceReason.Type;

/** Longest version string accepted from an operator or a device. */
export const MAX_OS_VERSION_LENGTH = 64;

/** A platform minimum may not defer longer than a year. */
export const MAX_OS_DEFERRAL_DAYS = 365;

const DAY_MS = 24 * 60 * 60 * 1_000;

/** The persisted rule for one platform. */
export type OsPolicyRule = {
  readonly platform: OsPolicyPlatform;
  /** `null` means no minimum is configured for this platform. */
  readonly minimumVersion: string | null;
  readonly enforcement: OsEnforcementMode;
  /** Grace period after the rule was last saved, in days. */
  readonly deferralDays: number;
  /** When the rule last changed; the anchor for the deferral window. */
  readonly updatedAt: Date;
};

export type OsPolicyRuleInput = {
  readonly platform: OsPolicyPlatform;
  readonly minimumVersion?: string | null;
  readonly enforcement?: OsEnforcementMode;
  readonly deferralDays?: number;
  readonly updatedAt: Date;
};

/**
 * Normalise an operator-entered minimum version.
 *
 * Accepts a dotted integer version, optionally labelled with its platform
 * ("macOS 14.6"). Marketing strings ("Sonoma") and partial versions are
 * rejected instead of guessed at: a guessed minimum would mark devices
 * compliant against a version the operator never chose.
 */
export const normalizeMinimumVersion = (value: string | null | undefined): string | null => {
  if (value === null || value === undefined) return null;

  const trimmed = value.trim();

  if (trimmed.length === 0) return null;

  const withoutLabel = trimmed.replace(/^(macos|mac os|os x|ipados|ios|windows|android)\s+/i, "");

  if (withoutLabel.length > MAX_OS_VERSION_LENGTH) return null;

  if (!/^\d+(?:\.\d+)*$/.test(withoutLabel)) return null;

  const major = Number.parseInt(withoutLabel, 10);

  return Number.isSafeInteger(major) && major > 0 ? withoutLabel : null;
};

const isValidVersion = (value: string | null | undefined): value is string =>
  typeof value === "string" && /^\d+(?:\.\d+)*$/.test(value.trim());

const clampDeferralDays = (value: number): number => {
  if (!Number.isFinite(value)) return 0;

  return Math.min(Math.max(Math.trunc(value), 0), MAX_OS_DEFERRAL_DAYS);
};

/** The deferral deadline for a rule, or `null` when it does not defer. */
export const osPolicyDeferralEndsAt = (rule: OsPolicyRule): Date | null => {
  const days = clampDeferralDays(rule.deferralDays);

  // A window only exists while a minimum is applied; an `off` rule keeps its
  // last deferral value but has no deadline to show.
  if (
    days <= 0 ||
    rule.enforcement === "off" ||
    normalizeMinimumVersion(rule.minimumVersion) === null
  )
    return null;

  return new Date(rule.updatedAt.getTime() + days * DAY_MS);
};

export type OsPolicyDeviceInput = {
  readonly proto?: string | null;
  readonly osVersion?: string | null;
  readonly osEdition?: string | null;
  readonly model?: string | null;
  /** `softwareupdate.install-state` reported by DDM, when the device reports it. */
  readonly osUpdateInstallState?: string | null;
  /** `softwareupdate.pending-version.os-version` reported by DDM. */
  readonly osUpdatePendingVersion?: string | null;
};

/**
 * Apple families Mattrax deliberately does not manage OS updates for.
 *
 * Apple's DDM enforcement declaration supports tvOS 18.4+ and visionOS 26+,
 * but Mattrax has no tvOS/watchOS/visionOS update guidance or remediation
 * path, and watchOS is not supported by Apple at all. Reporting them as
 * "not covered" hides them; `platform_unsupported` names the decision.
 */
export const APPLE_UNSUPPORTED_OS_POLICY_FAMILIES = ["tvos", "watchos", "visionos"] as const;

export type AppleUnsupportedOsPolicyFamily = (typeof APPLE_UNSUPPORTED_OS_POLICY_FAMILIES)[number];

/** The unsupported Apple family a device reports, or `null`. */
export const unsupportedAppleOsPolicyFamily = (
  device: OsPolicyDeviceInput,
): AppleUnsupportedOsPolicyFamily | null => {
  const edition = device.osEdition?.trim().toLowerCase() ?? "";

  if (!edition) return null;

  return APPLE_UNSUPPORTED_OS_POLICY_FAMILIES.find((family) => edition.startsWith(family)) ?? null;
};

/**
 * The Apple policy family a device belongs to.
 *
 * An Apple device with no edition at all keeps the historical macOS fallback
 * (`isMacOsDevice` does the same) so an inventory gap does not silently drop a
 * policy. iPhone/iPad model identifiers resolve the family when the marketing
 * name is missing.
 */
export const appleOsPolicyPlatform = (
  device: OsPolicyDeviceInput,
): AppleOsPolicyPlatform | null => {
  if (device.proto !== undefined && device.proto !== null && device.proto !== "apple") return null;

  if (isMacOsDevice(device)) return "macos";

  const edition = device.osEdition?.trim() ?? "";

  if (/^ipados/i.test(edition)) return "ipados";

  if (/^ios/i.test(edition)) return "ios";

  const model = device.model?.trim() ?? "";

  if (/ipad/i.test(model)) return "ipados";

  if (/iphone|ipod/i.test(model)) return "ios";

  return null;
};

/** The platform family a device belongs to, or `null` when none applies. */
export const osPolicyPlatformForDevice = (device: OsPolicyDeviceInput): OsPolicyPlatform | null => {
  switch (device.proto) {
    case "win":
      return "windows";
    case "android":
      return "android";
    case "apple":
      return appleOsPolicyPlatform(device);
    default:
      return null;
  }
};

/** The rule that applies to a device, if its family is configured. */
export const osPolicyRuleForDevice = (
  rules: ReadonlyArray<OsPolicyRule>,
  device: OsPolicyDeviceInput,
): OsPolicyRule | null => {
  const platform = osPolicyPlatformForDevice(device);

  if (!platform) return null;

  return rules.find((rule) => rule.platform === platform) ?? null;
};

/** The effective minimum: enforcement `off` means no minimum is applied. */
export const effectiveOsMinimumVersion = (rule: OsPolicyRule | null | undefined): string | null => {
  if (!rule || rule.enforcement === "off") return null;

  return normalizeMinimumVersion(rule.minimumVersion);
};

export type OsPolicyCapability = {
  readonly platform: OsPolicyPlatform;
  /** The platform API can enforce a minimum version, not just report it. */
  readonly minimumVersionEnforced: boolean;
  /** A deferral/grace window is honoured by the platform. */
  readonly deferralEnforced: boolean;
  /** Remediation is applied without an operator pressing a button. */
  readonly automatic: boolean;
  /** Stable identifier of the mechanism, for the UI and audit trail. */
  readonly mechanism:
    | "ddm-software-update"
    | "schedule-os-update"
    | "windows-update-ring"
    | "android-system-update";
  /** Human-readable description of what `enforce` actually does. */
  readonly description: string;
  /** What the platform cannot do, so the UI never promises it. */
  readonly limitation: string;
};

/**
 * Apple's DDM software-update enforcement declaration.
 *
 * The declaration takes the target version and the force-install date-time;
 * Apple applies it on the next declaration sync, without a command. It only
 * exists on supervised macOS 14+, iOS/iPadOS 17+, tvOS 18.4+ and visionOS 26+.
 */
const appleDdmCapability = (
  platform: AppleOsPolicyPlatform,
  label: string,
  minimum: string,
): OsPolicyCapability => ({
  platform,
  minimumVersionEnforced: true,
  deferralEnforced: true,
  automatic: true,
  mechanism: "ddm-software-update",
  description: `Enforce delivers Apple's DDM software-update enforcement declaration with the minimum as TargetOSVersion and the deferral window as TargetLocalDateTime. ${label} ${minimum}+ applies it on the next declaration sync.`,
  limitation:
    "Apple only installs a target version its servers still publish, and Mattrax has no GDMF lookup for iOS/iPadOS to verify that (macOS has SOFA), so a declaration can stay active without an update. Devices below the DDM minimum (iOS/iPadOS 17, macOS 14) or on legacy delivery need Apply update, which queues ScheduleOSUpdate; Apple has no absolute deadline in that command and removes it in 27. User-enrolled (BYOD) devices have no command path at all.",
});

/**
 * What each platform can actually do.
 *
 * This table is the single source of truth for the enforcement copy in the UI
 * and for the remediation generators below. It exists because "enforce" means
 * something different on every platform, and on two of them it does not mean
 * "minimum version".
 */
export const OS_POLICY_CAPABILITIES: Readonly<Record<OsPolicyPlatform, OsPolicyCapability>> = {
  macos: appleDdmCapability("macos", "macOS", "14.0"),
  ios: appleDdmCapability("ios", "iOS", "17.0"),
  ipados: appleDdmCapability("ipados", "iPadOS", "17.0"),
  windows: {
    platform: "windows",
    minimumVersionEnforced: false,
    deferralEnforced: true,
    automatic: true,
    mechanism: "windows-update-ring",
    description:
      "Enforce delivers Windows Update for Business settings: automatic updates on, a quality-update deferral and an install deadline derived from the grace window.",
    limitation:
      "Windows has no MDM setting that enforces a minimum OS version. The minimum remains a compliance check; only the update ring and deadline are applied.",
  },
  android: {
    platform: "android",
    minimumVersionEnforced: false,
    deferralEnforced: false,
    automatic: true,
    mechanism: "android-system-update",
    description:
      "Enforce sets the Android Management API systemUpdate policy to AUTO, so the device installs system updates automatically.",
    limitation:
      "Android has no minimum-version policy and its systemUpdate policy cannot express a deferral deadline. The minimum remains a compliance check.",
  },
};

export const osPolicyCapability = (platform: OsPolicyPlatform): OsPolicyCapability =>
  OS_POLICY_CAPABILITIES[platform];

/**
 * First OS release on which Apple defines the DDM software-update enforcement
 * declaration, per family. Apple has no watchOS support and Mattrax does not
 * manage tvOS/visionOS, so only these three are used.
 */
export const APPLE_DDM_SOFTWARE_UPDATE_MINIMUM: Readonly<Record<AppleOsPolicyPlatform, string>> = {
  macos: "14.0",
  ios: "17.0",
  ipados: "17.0",
};

/**
 * Whether the device's OS can apply Apple's software-update enforcement
 * declaration. A missing version stays false: the delivery path only injects
 * the declaration when it can prove the OS supports it.
 */
export const appleSoftwareUpdateEnforcementSupported = (device: OsPolicyDeviceInput): boolean => {
  const platform = appleOsPolicyPlatform(device);
  const version = device.osVersion?.trim();

  if (!platform || !version) return false;

  const comparison = compareVersionStrings(version, APPLE_DDM_SOFTWARE_UPDATE_MINIMUM[platform]);

  return comparison !== null && comparison >= 0;
};

/** The major component of a reported OS version, or null when unparseable. */
const majorOsVersion = (value: string | null | undefined): number | null => {
  const major = Number.parseInt((value ?? "").trim().split(".")[0] ?? "", 10);

  return Number.isFinite(major) ? major : null;
};

/** The OS release that removed Apple's `ScheduleOSUpdate` command. */
export const APPLE_SCHEDULE_OS_UPDATE_REMOVED_MAJOR = 27;

export type AppleOsUpdateInput = OsPolicyDeviceInput & {
  /** `device_apple.declaration_mode`; legacy delivery cannot apply declarations. */
  readonly declarationMode?: "ddm" | "legacy" | null;
  /** `device_apple.enrollment_mode`; user enrolment is never supervised. */
  readonly enrollmentMode?: "device" | "user" | null;
};

/**
 * Whether Apple's `ScheduleOSUpdate` command is a legal fallback for this
 * device. This is the same predicate the device-action picker advertises, so
 * a fleet bulk action can never promise a path the API rejects.
 */
export const appleScheduleOsUpdateSupported = (input: AppleOsUpdateInput): boolean => {
  if (input.proto !== "apple") return false;

  // User enrolment is BYOD, never supervised, and Apple forbids the command.
  if (input.enrollmentMode === "user") return false;

  const major = majorOsVersion(input.osVersion);

  // Apple removed the command in 27; the DDM declaration is the only path.
  if (major !== null && major >= APPLE_SCHEDULE_OS_UPDATE_REMOVED_MAJOR) return false;

  // macOS keeps the manual command even where DDM is available; the tenant
  // has always had that one-off control and Apple ignores it under a DDM
  // declaration, so it cannot fight the policy.
  if (isMacOsDevice(input)) return true;

  const edition = (input.osEdition ?? "").toLowerCase();
  const model = (input.model ?? "").toLowerCase();

  if (!/ios|ipados/.test(edition) && !/ipad|iphone|ipod/.test(model)) return false;

  // iOS/iPadOS only fall back where DDM is known to be unavailable: below 17
  // or a recorded legacy delivery mode. An unknown version is not proof.
  if (input.declarationMode === "legacy") return true;

  return major !== null && major < 17;
};

/**
 * The Apple update mechanism a bulk Apply can actually use, or `null` when
 * there is no safe action.
 *
 * DDM requires all of: an enforcing rule with a minimum (that is what compiles
 * the declaration), an OS Apple supports, DDM delivery, and a supervised
 * enrolment. Everything else may fall back to `ScheduleOSUpdate`, but only
 * when the command predicate allows it; otherwise the fleet must not offer an
 * Apply action at all.
 */
export const appleOsUpdateMechanism = (input: {
  readonly device: AppleOsUpdateInput;
  /** The persisted rule for the device's Apple family, if any. */
  readonly rule?: OsPolicyRule | null;
  readonly declarationMode?: "ddm" | "legacy" | null;
  readonly enrollmentMode?: "device" | "user" | null;
}): "ddm-software-update" | "schedule-os-update" | null => {
  const platform = appleOsPolicyPlatform(input.device);

  if (!platform) return null;

  const ddmAvailable =
    input.rule?.enforcement === "enforce" &&
    effectiveOsMinimumVersion(input.rule) !== null &&
    input.declarationMode !== "legacy" &&
    input.enrollmentMode !== "user" &&
    appleSoftwareUpdateEnforcementSupported(input.device);

  if (ddmAvailable) return "ddm-software-update";

  return appleScheduleOsUpdateSupported({
    ...input.device,
    declarationMode: input.declarationMode ?? null,
    enrollmentMode: input.enrollmentMode ?? null,
  })
    ? "schedule-os-update"
    : null;
};

export type OsUpdateKnowledge = "known" | "unknown";

/** One device's compliance result. */
export const OsComplianceInfo = Schema.Struct({
  status: OsComplianceStatus,
  reason: OsComplianceReason,
  platform: Schema.NullOr(OsPolicyPlatform),
  currentVersion: Schema.NullOr(Schema.String),
  /** The configured minimum, when the rule applies. */
  minimumVersion: Schema.NullOr(Schema.String),
  /** The version that would make this device compliant (or the available update). */
  targetVersion: Schema.NullOr(Schema.String),
  /** Newest release the feed knows about, independent of the minimum. */
  latestVersion: Schema.NullOr(Schema.String),
  enforcement: OsEnforcementMode,
  /** True when an active minimum rule is being applied by the platform. */
  enforced: Schema.Boolean,
  /** Whether newer-release knowledge is known for this platform. */
  updateKnowledge: Schema.Literals(["known", "unknown"]),
  /** ISO timestamp when an active deferral ends, otherwise null. */
  deferralEndsAt: Schema.NullOr(Schema.String),
});

export type OsComplianceInfo = typeof OsComplianceInfo.Type;

const unknown = (input: {
  readonly reason: OsComplianceReason;
  readonly platform?: OsPolicyPlatform | null;
  readonly currentVersion?: string | null;
  readonly minimumVersion?: string | null;
  readonly latestVersion?: string | null;
  readonly enforcement?: OsEnforcementMode;
  readonly deferralEndsAt?: string | null;
}): OsComplianceInfo => ({
  status: "unknown",
  reason: input.reason,
  platform: input.platform ?? null,
  currentVersion: input.currentVersion ?? null,
  minimumVersion: input.minimumVersion ?? null,
  targetVersion: null,
  latestVersion: input.latestVersion ?? null,
  enforcement: input.enforcement ?? "off",
  enforced: false,
  updateKnowledge: "unknown",
  deferralEndsAt: input.deferralEndsAt ?? null,
});

const isoOrNull = (value: Date | null): string | null => (value ? value.toISOString() : null);

export type DeriveOsComplianceOptions = {
  /** Injectable clock so deferral boundaries are testable. */
  readonly now?: Date;
  /** macOS support window used by the SOFA comparison. */
  readonly supportedMajorCount?: number;
};

/**
 * Derive one device's OS compliance.
 *
 * Order matters:
 *
 * 1. A device whose family is not covered is `unknown`, never compliant;
 *    tvOS/watchOS/visionOS get the distinct `platform_unsupported` reason.
 * 2. A missing or unparseable version is `unknown`.
 * 3. The configured minimum is checked first. A device inside an active
 *    deferral window is `update-available` (deferred), not `below-minimum`.
 * 4. Apple DDM pending-update state is checked next: `update-available` when
 *    Apple reports a newer version is downloading, prepared or installing.
 * 5. macOS then consults SOFA for newer security releases and major upgrades.
 *    Windows and Android have no feed, so meeting their minimum is
 *    `compliant` with `updateKnowledge: "unknown"`.
 */
export const deriveOsCompliance = (
  device: OsPolicyDeviceInput,
  rules: ReadonlyArray<OsPolicyRule>,
  catalog: MacOsUpdateCatalog | null | undefined,
  options: DeriveOsComplianceOptions = {},
): OsComplianceInfo => {
  const platform = osPolicyPlatformForDevice(device);
  const rule = platform ? (rules.find((entry) => entry.platform === platform) ?? null) : null;

  if (!platform) {
    const unsupported = unsupportedAppleOsPolicyFamily(device);

    return unknown({
      reason: unsupported ? "platform_unsupported" : "platform_not_covered",
      currentVersion: device.osVersion?.trim() || null,
    });
  }

  const enforcement = rule?.enforcement ?? "off";
  const minimum = effectiveOsMinimumVersion(rule);
  const reported = device.osVersion?.trim() || null;
  const now = options.now ?? new Date();

  if (!reported)
    return unknown({
      reason: "version_unknown",
      platform,
      minimumVersion: minimum,
      enforcement,
    });

  const currentVersion = reported;

  if (!isValidVersion(currentVersion))
    return unknown({
      reason: "version_unknown",
      platform,
      currentVersion: reported,
      minimumVersion: minimum,
      enforcement,
    });

  const deferralEndsAt = rule ? osPolicyDeferralEndsAt(rule) : null;
  const deferred = deferralEndsAt !== null && now.getTime() < deferralEndsAt.getTime();
  const deferralIso = isoOrNull(deferralEndsAt);

  if (minimum) {
    const comparison = compareVersionStrings(currentVersion, minimum);

    if (comparison === null)
      return unknown({
        reason: "comparison_failed",
        platform,
        currentVersion,
        minimumVersion: minimum,
        enforcement,
        deferralEndsAt: deferralIso,
      });

    if (comparison < 0) {
      // A deferral only softens the result: the device is still behind, but
      // the operator gave it time. Once the window closes the same comparison
      // reports below-minimum, so there is no hidden state to expire.
      if (deferred)
        return {
          status: "update-available",
          reason: "deferral_active",
          platform,
          currentVersion,
          minimumVersion: minimum,
          targetVersion: minimum,
          latestVersion: null,
          enforcement,
          enforced: false,
          updateKnowledge: "unknown",
          deferralEndsAt: deferralIso,
        };

      return {
        status: "below-minimum",
        reason: "below_minimum",
        platform,
        currentVersion,
        minimumVersion: minimum,
        targetVersion: minimum,
        latestVersion: null,
        enforcement,
        enforced: enforcement === "enforce",
        updateKnowledge: "unknown",
        deferralEndsAt: deferralIso,
      };
    }
  }

  // DDM reports an update it has downloaded, prepared or started installing,
  // and the version it is moving to. That is real evidence of a pending update
  // even where Mattrax has no public release feed (iOS/iPadOS) or the feed is
  // older than the device's own report (macOS).
  const reportedPendingVersion = device.osUpdatePendingVersion;
  const pendingVersion = isValidVersion(reportedPendingVersion)
    ? reportedPendingVersion.trim()
    : null;
  const installState = device.osUpdateInstallState?.trim().toLowerCase() || null;
  const updatePending =
    (pendingVersion !== null && (compareVersionStrings(pendingVersion, currentVersion) ?? 0) > 0) ||
    installState === "downloading" ||
    installState === "prepared" ||
    installState === "installing";

  if (platform !== "macos") {
    // No feed exists for Windows, Android or iOS/iPadOS. The minimum is the
    // only fact we can check; a pending DDM update is only meaningful under a
    // configured, non-off rule, so it cannot bypass the policy state.
    if (!minimum)
      return unknown({
        reason: rule ? "policy_off" : "policy_not_configured",
        platform,
        currentVersion,
        minimumVersion: null,
        enforcement,
        deferralEndsAt: deferralIso,
      });

    // DDM is the only update signal iOS/iPadOS have beyond the minimum.
    if (updatePending && (platform === "ios" || platform === "ipados"))
      return {
        status: "update-available",
        reason: "ddm_update_pending",
        platform,
        currentVersion,
        minimumVersion: minimum,
        targetVersion: pendingVersion,
        latestVersion: pendingVersion,
        enforcement,
        enforced: false,
        updateKnowledge: "known",
        deferralEndsAt: deferralIso,
      };

    return {
      status: "compliant",
      reason: "up_to_date_minimum_only",
      platform,
      currentVersion,
      minimumVersion: minimum,
      targetVersion: minimum,
      latestVersion: null,
      enforcement,
      enforced: false,
      updateKnowledge: "unknown",
      deferralEndsAt: deferralIso,
    };
  }

  // macOS pending state also only means something under a configured minimum;
  // without one the SOFA feed remains the source of truth.
  if (updatePending && minimum)
    return {
      status: "update-available",
      reason: "ddm_update_pending",
      platform,
      currentVersion,
      minimumVersion: minimum,
      targetVersion: pendingVersion,
      latestVersion: pendingVersion,
      enforcement,
      enforced: false,
      updateKnowledge: "known",
      deferralEndsAt: deferralIso,
    };

  const update = deriveSoftwareUpdate(
    device,
    catalog,
    options.supportedMajorCount === undefined
      ? {}
      : { supportedMajorCount: options.supportedMajorCount },
  );

  if (update.status === "unknown") {
    const map: Partial<Record<typeof update.code, OsComplianceReason>> = {
      version_unknown: "version_unknown",
      version_not_in_feed: "version_not_in_feed",
      comparison_failed: "comparison_failed",
      feed_unavailable: "feed_unavailable",
      feed_disabled: "feed_disabled",
    };

    return unknown({
      reason: map[update.code] ?? "feed_unavailable",
      platform,
      currentVersion,
      minimumVersion: minimum,
      latestVersion: update.latestVersion,
      enforcement,
      deferralEndsAt: deferralIso,
    });
  }

  if (update.status === "up_to_date")
    return {
      status: "compliant",
      reason: "up_to_date",
      platform,
      currentVersion,
      minimumVersion: minimum,
      targetVersion: update.latestVersion ?? null,
      latestVersion: update.latestVersion,
      enforcement,
      enforced: false,
      updateKnowledge: "known",
      deferralEndsAt: deferralIso,
    };

  // `security_update_required` and `update_available` both mean the device
  // should move to a newer release; the UI explains which one from the target.
  return {
    status: "update-available",
    reason: "update_available",
    platform,
    currentVersion,
    minimumVersion: minimum,
    targetVersion: update.latestVersion ?? update.requiredMinimumVersion ?? null,
    latestVersion: update.latestVersion,
    enforcement,
    enforced: false,
    updateKnowledge: "known",
    deferralEndsAt: deferralIso,
  };
};

export type OsComplianceCounts = {
  readonly total: number;
  readonly compliant: number;
  readonly updateAvailable: number;
  readonly belowMinimum: number;
  readonly deferred: number;
  readonly unknown: number;
  /** Devices below an enforced minimum. */
  readonly enforcedBelowMinimum: number;
};

export const countOsCompliance = (infos: ReadonlyArray<OsComplianceInfo>): OsComplianceCounts => {
  let compliant = 0;
  let updateAvailable = 0;
  let belowMinimum = 0;
  let deferred = 0;
  let unknown = 0;
  let enforcedBelowMinimum = 0;

  for (const info of infos) {
    switch (info.status) {
      case "compliant":
        compliant += 1;
        break;
      case "update-available":
        updateAvailable += 1;

        if (info.reason === "deferral_active") deferred += 1;

        break;
      case "below-minimum":
        belowMinimum += 1;

        if (info.enforced) enforcedBelowMinimum += 1;

        break;
      case "unknown":
        unknown += 1;
        break;
    }
  }

  return {
    total: infos.length,
    compliant,
    updateAvailable,
    belowMinimum,
    deferred,
    unknown,
    enforcedBelowMinimum,
  };
};

/** Worst-first ordering for the "who is behind" list. */
const STATUS_RANK: Record<OsComplianceStatus, number> = {
  "below-minimum": 0,
  "update-available": 1,
  unknown: 2,
  compliant: 3,
};

export const osComplianceRank = (status: OsComplianceStatus): number => STATUS_RANK[status];

const plural = (count: number, singular: string, pluralForm = `${singular}s`) =>
  count === 1 ? singular : pluralForm;

/** Human-readable explanation used by badges, tooltips and the fleet table. */
export const osComplianceReasonText = (info: OsComplianceInfo): string => {
  switch (info.reason) {
    case "up_to_date":
      return info.latestVersion
        ? `Up to date with ${info.latestVersion}.`
        : "Up to date with the published release.";
    case "up_to_date_minimum_only":
      return info.minimumVersion
        ? `Meets the ${info.minimumVersion} minimum. Newer releases cannot be checked on this platform.`
        : "Meets the configured minimum. Newer releases cannot be checked on this platform.";
    case "update_available":
      return info.targetVersion
        ? `Version ${info.targetVersion} is available.`
        : "A newer release is available.";
    case "ddm_update_pending":
      return info.targetVersion
        ? `Apple reports ${info.targetVersion} as pending; the update has been downloaded, prepared or started installing.`
        : "Apple reports a software update is pending install.";
    case "below_minimum":
      return info.minimumVersion
        ? `Below the ${info.minimumVersion} minimum.`
        : "Below the configured minimum version.";
    case "deferral_active":
      return info.deferralEndsAt
        ? `Below the minimum, but the deferral window runs until ${info.deferralEndsAt}.`
        : "Below the minimum, but still inside the deferral window.";
    case "policy_off":
      return "OS version policy is switched off for this platform.";
    case "policy_not_configured":
      return "No minimum version is configured for this platform.";
    case "platform_not_covered":
      return "OS version compliance covers macOS, iOS, iPadOS, Windows and Android only.";
    case "platform_unsupported":
      return "Mattrax does not manage OS update policy for tvOS, watchOS or visionOS. The device is reported but is never evaluated as compliant.";
    case "version_unknown":
      return "The device has not reported a comparable OS version.";
    case "version_not_in_feed":
      return "This macOS version is not in the update feed yet.";
    case "comparison_failed":
      return "The reported OS version could not be compared with the minimum.";
    case "feed_disabled":
      return "The macOS update feed is disabled on this deployment.";
    case "feed_unavailable":
      return "The macOS update feed is unavailable, so newer releases are unknown.";
  }
};

/** Compact badge label; null means the row has no OS status to show. */
export const osComplianceLabel = (info: OsComplianceInfo | null | undefined): string | null => {
  switch (info?.status) {
    case "below-minimum":
      return "Below minimum";
    case "update-available":
      return info.reason === "deferral_active" ? "Update deferred" : "Update available";
    case "compliant":
      return "Compliant";
    case "unknown":
      if (info.reason === "platform_not_covered") return null;

      return info.reason === "platform_unsupported" ? "Not supported" : "Unknown";
    default:
      return null;
  }
};

export const osComplianceSummaryText = (counts: OsComplianceCounts): string => {
  const parts = [
    counts.belowMinimum > 0
      ? `${counts.belowMinimum} ${plural(counts.belowMinimum, "device")} below minimum`
      : null,
    counts.updateAvailable > 0
      ? `${counts.updateAvailable} ${plural(counts.updateAvailable, "device")} with updates`
      : null,
    counts.unknown > 0 ? `${counts.unknown} ${plural(counts.unknown, "device")} unknown` : null,
  ].filter((value): value is string => value !== null);

  if (parts.length === 0) return "Every evaluated device is compliant.";

  return parts.join(" · ");
};

export const osPolicyRuleFromRow = (row: {
  readonly platform: string;
  readonly minimumVersion: string | null;
  readonly enforcement: string;
  readonly deferralDays: number;
  readonly updatedAt: Date;
}): OsPolicyRule => ({
  platform: OS_POLICY_PLATFORMS.find((platform) => platform === row.platform) ?? "macos",
  minimumVersion: row.minimumVersion,
  enforcement: OS_ENFORCEMENT_MODES.find((enforcement) => enforcement === row.enforcement) ?? "off",
  deferralDays: clampDeferralDays(row.deferralDays),
  updatedAt: row.updatedAt,
});

/** Every platform, with the stored rule or an in-memory default. */
export const completeOsPolicy = (rules: ReadonlyArray<OsPolicyRule>): ReadonlyArray<OsPolicyRule> =>
  OS_POLICY_PLATFORMS.map(
    (platform) =>
      rules.find((rule) => rule.platform === platform) ?? {
        platform,
        minimumVersion: null,
        enforcement: "off",
        deferralDays: 0,
        updatedAt: new Date(0),
      },
  );

// ─── Policy configuration kind ───────────────────────────────────

/**
 * Reserved key of the tenant's default OS-update policy.
 *
 * The settings page is a shortcut over this policy: it writes the same
 * configuration kinds an operator could add to any policy, so a tenant that
 * never creates one keeps working. The key is stored on the policy row rather
 * than inferred from its name, so renaming the policy cannot detach it from the
 * settings page.
 */
export const OS_UPDATE_SYSTEM_POLICY_KEY = "os-updates";

/** Default name for the system policy created by the settings page. */
export const OS_UPDATE_SYSTEM_POLICY_NAME = "OS updates";

/**
 * The configuration kind carrying one platform's rule.
 *
 * Kinds are per platform, not one kind with a list: the resolver picks one
 * winner per kind, and a macOS minimum cannot sensibly compete with an iOS one.
 * This also lets a policy target only the families it means to manage.
 */
export const osUpdateConfigurationKind = (platform: OsPolicyPlatform): string => {
  switch (platform) {
    case "macos":
    case "ios":
    case "ipados":
      return `mttx.apple.osUpdate.${platform}`;
    case "windows":
      return "mttx.windows.osUpdate";
    case "android":
      return "mttx.android.osUpdate";
  }
};

/** Parse an OS-update configuration kind, or null when it is not one. */
export const parseOsUpdateConfigurationKind = (kind: string): OsPolicyPlatform | null => {
  for (const platform of OS_POLICY_PLATFORMS)
    if (kind === osUpdateConfigurationKind(platform)) return platform;

  return null;
};

export const isOsUpdateConfigurationKind = (kind: string): boolean =>
  parseOsUpdateConfigurationKind(kind) !== null;

/** The persisted payload of an OS-update configuration. */
export const OsUpdateConfiguration = Schema.Struct({
  minimumVersion: Schema.NullOr(Schema.String),
  enforcement: OsEnforcementMode,
  deferralDays: Schema.Finite,
  /**
   * When this platform's rule was last saved, as epoch milliseconds. Each
   * platform carries its own anchor so saving iOS does not restart macOS's
   * deferral window. Older payloads omit it and fall back to the policy's
   * update time.
   */
  savedAtMs: Schema.optional(Schema.NullOr(Schema.Finite)),
});

export type OsUpdateConfiguration = typeof OsUpdateConfiguration.Type;

/**
 * Decode and normalise a configuration payload.
 *
 * A payload written by an older client may carry a marketing version or a
 * deferral outside the accepted range; it is rejected rather than guessed at,
 * because a guessed minimum would mark devices compliant against a version the
 * operator never chose. The caller stores the normalised form.
 */
export const parseOsUpdateConfiguration = (
  value: unknown,
): { readonly ok: true; readonly value: OsUpdateConfiguration } | { readonly ok: false } => {
  const decoded = Option.getOrUndefined(Schema.decodeUnknownOption(OsUpdateConfiguration)(value));

  if (!decoded) return { ok: false };

  const minimumVersion = normalizeMinimumVersion(decoded.minimumVersion);

  if (decoded.minimumVersion !== null && minimumVersion === null) return { ok: false };

  if (
    !Number.isFinite(decoded.deferralDays) ||
    decoded.deferralDays < 0 ||
    decoded.deferralDays > MAX_OS_DEFERRAL_DAYS
  )
    return { ok: false };

  if (decoded.enforcement !== "off" && minimumVersion === null) return { ok: false };

  const savedAtMs =
    decoded.savedAtMs === null ||
    decoded.savedAtMs === undefined ||
    !Number.isFinite(decoded.savedAtMs)
      ? null
      : Math.trunc(decoded.savedAtMs);

  return {
    ok: true,
    value: {
      minimumVersion,
      enforcement: decoded.enforcement,
      deferralDays: clampDeferralDays(decoded.deferralDays),
      ...(savedAtMs === null ? {} : { savedAtMs }),
    },
  };
};

/** The configuration payload for a rule, as stored on a policy. */
export const osUpdateConfigurationFromRule = (
  rule: Pick<OsPolicyRule, "minimumVersion" | "enforcement" | "deferralDays">,
  savedAtMs?: number | null,
): OsUpdateConfiguration => ({
  minimumVersion: normalizeMinimumVersion(rule.minimumVersion),
  enforcement: rule.enforcement,
  deferralDays: clampDeferralDays(rule.deferralDays),
  ...(savedAtMs !== undefined && savedAtMs !== null && Number.isFinite(savedAtMs)
    ? { savedAtMs: Math.trunc(savedAtMs) }
    : {}),
});

/**
 * Build the rule a policy configuration represents.
 *
 * A rule written by the current code carries its own `savedAtMs` anchor, so
 * saving one platform does not restart another's deferral window. Older
 * payloads omit it; those fall back to `updatedAt`, the policy save time that
 * originally anchored the whole policy.
 */
export const osPolicyRuleFromConfiguration = (input: {
  readonly kind: string;
  readonly data: unknown;
  readonly updatedAt: Date | string;
}): OsPolicyRule | null => {
  const platform = parseOsUpdateConfigurationKind(input.kind);

  if (!platform) return null;

  const parsed = parseOsUpdateConfiguration(input.data);

  if (!parsed.ok) return null;

  const fallbackUpdatedAt =
    input.updatedAt instanceof Date ? input.updatedAt : new Date(input.updatedAt);
  const savedAt =
    parsed.value.savedAtMs === null || parsed.value.savedAtMs === undefined
      ? null
      : new Date(parsed.value.savedAtMs);

  return {
    platform,
    minimumVersion: parsed.value.minimumVersion,
    enforcement: parsed.value.enforcement,
    deferralDays: parsed.value.deferralDays,
    updatedAt:
      savedAt && Number.isFinite(savedAt.getTime())
        ? savedAt
        : Number.isFinite(fallbackUpdatedAt.getTime())
          ? fallbackUpdatedAt
          : new Date(0),
  };
};

/**
 * Windows Update for Business settings generated from a rule and the tenant's
 * Windows-specific policy.
 *
 * This is an update ring, not a minimum-version enforcement: Windows has no
 * CSP that refuses to run an OS older than a chosen build. The node list says
 * what is actually delivered.
 */
export type WindowsOsUpdateNode = {
  readonly omaUri: string;
  readonly value: string;
  readonly format: "int" | "chr";
};

/** Driver handling Windows can express over OMA-DM. */
export const WINDOWS_DRIVER_POLICIES = ["automatic", "defer"] as const;

export type WindowsDriverPolicy = (typeof WINDOWS_DRIVER_POLICIES)[number];

/** Where a feature-update target can be held before it starts rolling out. */
export type WindowsUpdateSettings = {
  readonly qualityDeferralDays: number;
  readonly qualityDeadlineDays: number;
  readonly qualityGraceDays: number;
  readonly qualityPauseUntil: Date | null;
  readonly featureTargetVersion: string | null;
  readonly featureTargetProduct: string | null;
  readonly featureDeferralDays: number;
  readonly featureDeadlineDays: number;
  readonly featureGraceDays: number;
  readonly featureRolloutStartAt: Date | null;
  readonly featurePauseUntil: Date | null;
  readonly driverMode: WindowsDriverPolicy;
  readonly expedite: {
    readonly kbId: string;
    readonly startsAt: Date;
    readonly endsAt: Date;
    readonly deadlineDays: number;
  } | null;
};

/** The stored row, before the expedite columns are folded into one object. */
export type WindowsUpdatePolicyRow = {
  readonly qualityDeferralDays: number;
  readonly qualityDeadlineDays: number;
  readonly qualityGraceDays: number;
  readonly qualityPauseUntil: Date | null;
  readonly featureTargetVersion: string | null;
  readonly featureTargetProduct: string | null;
  readonly featureDeferralDays: number;
  readonly featureDeadlineDays: number;
  readonly featureGraceDays: number;
  readonly featureRolloutStartAt: Date | null;
  readonly featurePauseUntil: Date | null;
  readonly driverMode: string;
  readonly expediteKbId: string | null;
  readonly expediteStartsAt: Date | null;
  readonly expediteEndsAt: Date | null;
  readonly expediteDeadlineDays: number | null;
};

export const DEFAULT_WINDOWS_UPDATE_SETTINGS: WindowsUpdateSettings = {
  qualityDeferralDays: 0,
  qualityDeadlineDays: 0,
  qualityGraceDays: 0,
  qualityPauseUntil: null,
  featureTargetVersion: null,
  featureTargetProduct: null,
  featureDeferralDays: 0,
  featureDeadlineDays: 0,
  featureGraceDays: 0,
  featureRolloutStartAt: null,
  featurePauseUntil: null,
  driverMode: "automatic",
  expedite: null,
};

const clampInt = (value: number, min: number, max: number): number => {
  if (!Number.isFinite(value)) return min;

  return Math.min(Math.max(Math.trunc(value), min), max);
};

/**
 * Settings shown before the tenant has saved the Windows-specific row.
 *
 * The legacy OS rule still delivers an update ring; opening the card and
 * saving it without edits must not replace that ring with zero deferrals. These
 * defaults mirror the legacy node generation so the first save is a no-op.
 */
export const windowsUpdateSettingsDefaultsForRule = (
  rule: OsPolicyRule | null | undefined,
): WindowsUpdateSettings => {
  const days = rule ? clampInt(rule.deferralDays, 0, 365) : 0;

  return {
    ...DEFAULT_WINDOWS_UPDATE_SETTINGS,
    qualityDeferralDays: Math.min(days, 30),
    qualityDeadlineDays: Math.min(days, 30),
    qualityGraceDays: Math.min(days, 7),
    featureGraceDays: Math.min(days, 7),
    featureDeferralDays: days,
  };
};

/**
 * Fold a persisted row into the domain shape. A partial expedite row is
 * dropped rather than half-applied: a KB id without a window cannot deliver
 * anything, and guessing dates would silently change every device's ring.
 */
export const windowsUpdateSettingsFromRow = (
  row: WindowsUpdatePolicyRow,
): WindowsUpdateSettings => ({
  qualityDeferralDays: clampInt(row.qualityDeferralDays, 0, 30),
  qualityDeadlineDays: clampInt(row.qualityDeadlineDays, 0, 30),
  qualityGraceDays: clampInt(row.qualityGraceDays, 0, 7),
  qualityPauseUntil: row.qualityPauseUntil,
  featureTargetVersion: row.featureTargetVersion?.trim() || null,
  featureTargetProduct: row.featureTargetProduct?.trim() || null,
  featureDeferralDays: clampInt(row.featureDeferralDays, 0, 365),
  featureDeadlineDays: clampInt(row.featureDeadlineDays, 0, 30),
  featureGraceDays: clampInt(row.featureGraceDays, 0, 7),
  featureRolloutStartAt: row.featureRolloutStartAt,
  featurePauseUntil: row.featurePauseUntil,
  driverMode: row.driverMode === "defer" ? "defer" : "automatic",
  expedite:
    row.expediteKbId && row.expediteStartsAt && row.expediteEndsAt
      ? {
          kbId: row.expediteKbId,
          startsAt: row.expediteStartsAt,
          endsAt: row.expediteEndsAt,
          deadlineDays: clampInt(row.expediteDeadlineDays ?? 0, 0, 30),
        }
      : null,
});

/**
 * Known Windows release markers and the build that first carries them.
 *
 * Windows inventory reports a build (`10.0.26100`), not DisplayVersion, so a
 * feature target expressed the way an administrator says it ("24H2") needs
 * this mapping to answer "has this device reached the target?". It is a
 * reporting aid only: the CSP target is still the marker Microsoft expects.
 */
type WindowsReleaseBuilds = Readonly<Record<string, Readonly<Record<string, string>>>>;

const WINDOWS_RELEASE_BUILDS = {
  "windows 11": {
    "21H2": "10.0.22000",
    "22H2": "10.0.22621",
    "23H2": "10.0.22631",
    "24H2": "10.0.26100",
    "25H2": "10.0.26200",
  },
  "windows 10": {
    "21H2": "10.0.19044",
    "22H2": "10.0.19045",
  },
} satisfies WindowsReleaseBuilds;

export const normalizeWindowsProduct = (value: string | null | undefined): string | null => {
  const product = value?.trim().toLowerCase() ?? "";

  if (!product) return null;

  if (product === "11" || product === "windows 11") return "windows 11";

  if (product === "10" || product === "windows 10") return "windows 10";

  return product;
};

/** The minimum build that satisfies a feature target, or `null` when unknown. */
export const windowsFeatureTargetBuild = (
  product: string | null | undefined,
  version: string | null | undefined,
): string | null => {
  const target = version?.trim() ?? "";
  const normalizedProduct = normalizeWindowsProduct(product);

  if (!target) return null;

  // A dotted target is already a build floor; accept it without a lookup.
  if (/^\d+(?:\.\d+)+$/.test(target)) return target;

  if (!normalizedProduct) return null;

  const builds =
    normalizedProduct === "windows 11"
      ? WINDOWS_RELEASE_BUILDS["windows 11"]
      : normalizedProduct === "windows 10"
        ? WINDOWS_RELEASE_BUILDS["windows 10"]
        : {};

  return builds[target.toUpperCase() as keyof typeof builds] ?? null;
};

export type WindowsFeatureTargetProgress = {
  readonly targetVersion: string;
  readonly targetProduct: string | null;
  /** Null means Mattrax has no build mapping for this release marker. */
  readonly minimumBuild: string | null;
  readonly reached: number;
  readonly below: number;
  /** Devices with no reported build, or a target with no known build floor. */
  readonly unknown: number;
};

export type WindowsFeatureTargetDeviceStatus = "reached" | "below" | "unknown";

/**
 * Classify one reported Windows build against a feature target.
 *
 * This is the single decision `windowsFeatureTargetProgress` and the fleet
 * grouping share. Windows inventory stores `osVersion` as the product version
 * (`10.0.22631`) and `osBuild` without the product prefix (`22631.4890`), so a
 * build is only accepted as a fallback when it is a full dotted version.
 */
export const windowsFeatureTargetDeviceStatus = (
  device: { readonly osVersion?: string | null; readonly osBuild?: string | null },
  settings: Pick<WindowsUpdateSettings, "featureTargetProduct" | "featureTargetVersion">,
): WindowsFeatureTargetDeviceStatus => {
  const targetVersion = settings.featureTargetVersion?.trim();

  if (!targetVersion) return "unknown";

  const minimumBuild = windowsFeatureTargetBuild(settings.featureTargetProduct, targetVersion);

  if (!minimumBuild) return "unknown";

  const version = device.osVersion?.trim() || "";
  const build = device.osBuild?.trim() || "";
  const reported = version || (build.split(".").filter(Boolean).length >= 3 ? build : "");
  const order = reported ? compareVersionStrings(reported, minimumBuild) : null;

  if (order === null) return "unknown";

  return order >= 0 ? "reached" : "below";
};

export type WindowsFeatureTargetVersionBucket = {
  readonly version: string | null;
  readonly status: WindowsFeatureTargetDeviceStatus;
  readonly count: number;
};

/**
 * Group devices by the version they report and their status against a target.
 *
 * The fleet page already groups devices by version; this is the same idea for
 * one ring, so the progress card shows which builds make up each count instead
 * of only a total.
 */
export const windowsFeatureTargetVersionBuckets = (
  devices: ReadonlyArray<{
    readonly osVersion?: string | null;
    readonly osBuild?: string | null;
    readonly count?: number;
  }>,
  settings: Pick<WindowsUpdateSettings, "featureTargetProduct" | "featureTargetVersion">,
): ReadonlyArray<WindowsFeatureTargetVersionBucket> => {
  const buckets = new Map<
    string,
    { version: string | null; status: WindowsFeatureTargetDeviceStatus; count: number }
  >();

  for (const device of devices) {
    const version = device.osVersion?.trim() || device.osBuild?.trim() || null;
    const status = windowsFeatureTargetDeviceStatus(device, settings);
    const key = `${version ?? "\u0000unknown"}:\u0000${status}`;
    const existing = buckets.get(key);

    if (existing) existing.count += device.count ?? 1;
    else buckets.set(key, { version, status, count: device.count ?? 1 });
  }

  return [...buckets.values()].sort((left, right) => {
    const version = (right.version ?? "").localeCompare(left.version ?? "", undefined, {
      numeric: true,
    });

    if (version !== 0) return version;

    return left.status.localeCompare(right.status);
  });
};

/**
 * Count Windows devices against a feature target.
 *
 * `unknown` is never folded into `below` or `reached`: a device that did not
 * report a build (or a target Mattrax cannot map to a build) is unknown, which
 * is the honest answer and keeps the UI from claiming a rollout succeeded.
 */
export const windowsFeatureTargetProgress = (
  devices: ReadonlyArray<{
    readonly osVersion?: string | null;
    readonly osBuild?: string | null;
    /** Devices represented by this grouped row; defaults to one. */
    readonly count?: number;
  }>,
  settings: Pick<WindowsUpdateSettings, "featureTargetProduct" | "featureTargetVersion">,
): WindowsFeatureTargetProgress | null => {
  const targetVersion = settings.featureTargetVersion?.trim();

  if (!targetVersion) return null;

  const minimumBuild = windowsFeatureTargetBuild(settings.featureTargetProduct, targetVersion);

  if (!minimumBuild)
    return {
      targetVersion,
      targetProduct: settings.featureTargetProduct,
      minimumBuild: null,
      reached: 0,
      below: 0,
      unknown: devices.reduce((total, device) => total + (device.count ?? 1), 0),
    };

  let reached = 0;
  let below = 0;
  let unknown = 0;

  for (const device of devices) {
    const value = device.count ?? 1;
    const status = windowsFeatureTargetDeviceStatus(device, settings);

    if (status === "reached") reached += value;
    else if (status === "below") below += value;
    else unknown += value;
  }

  return {
    targetVersion,
    targetProduct: settings.featureTargetProduct,
    minimumBuild,
    reached,
    below,
    unknown,
  };
};

/**
 * Cross-field validation shared by the API and the settings UI.
 *
 * Returns a sentence an operator can act on, or `undefined`. Range clamping
 * happens before persistence; this function rejects combinations that would
 * produce a misleading delivery (for example a target version without its
 * product, or an expedite window with no end).
 */
export const windowsUpdatePolicyProblem = (
  settings: WindowsUpdateSettings,
  now: Date = new Date(),
  options: { readonly allowPastExpedite?: boolean } = {},
): string | undefined => {
  const targetVersion = settings.featureTargetVersion?.trim() || null;
  const targetProduct = settings.featureTargetProduct?.trim() || null;

  if (Boolean(targetVersion) !== Boolean(targetProduct))
    return "Set both a feature-update target version and product, or neither.";

  if (targetVersion && !/^[A-Za-z0-9][A-Za-z0-9._-]{0,31}$/.test(targetVersion))
    return "The feature-update target is not a Windows release marker (for example 24H2).";

  if (targetVersion && !windowsFeatureTargetBuild(targetProduct, targetVersion))
    return "The feature-update target is not a known Windows release marker (for example 24H2). Exact build numbers are not accepted.";

  const qualityPause = settings.qualityPauseUntil;
  if (qualityPause && qualityPause > new Date(now.getTime() + 35 * DAY_MS))
    return "Quality updates can be paused for at most 35 days.";

  const featurePause = settings.featurePauseUntil;
  if (featurePause && featurePause > new Date(now.getTime() + 60 * DAY_MS))
    return "Feature updates can be paused for at most 60 days.";

  if (settings.featureRolloutStartAt && settings.featurePauseUntil)
    return "Use either a rollout start or a feature pause, not both.";

  const expedite = settings.expedite;

  if (expedite) {
    if (!/^KB\d{6,8}$/i.test(expedite.kbId))
      return "Enter the expedited update as a KB number, for example KB5040442.";

    if (expedite.endsAt <= expedite.startsAt)
      return "The expedited window must end after it starts.";

    if (expedite.endsAt <= now && options.allowPastExpedite !== true)
      return "The expedited window is already over. Choose a future end date.";

    if (expedite.endsAt.getTime() - expedite.startsAt.getTime() > 35 * DAY_MS)
      return "The expedited window can run for at most 35 days.";
  }

  return undefined;
};

/**
 * Validate the expedite fields before they are folded into one object.
 *
 * `windowsUpdateSettingsFromPayload` silently drops a partial expedite window;
 * the API must reject it instead of saving a KB id that does nothing.
 */
export const windowsUpdatePayloadProblem = (
  payload: WindowsUpdateSettingsPayload,
): string | undefined => {
  const hasAny =
    Boolean(payload.expediteKbId?.trim()) ||
    Boolean(payload.expediteStartsAt) ||
    Boolean(payload.expediteEndsAt) ||
    payload.expediteDeadlineDays !== null;

  if (!hasAny) return undefined;

  if (!payload.expediteKbId?.trim() || !payload.expediteStartsAt || !payload.expediteEndsAt)
    return "Set the KB number, start and end of an expedited window, or clear all four fields.";

  return undefined;
};

/** The CSP value for a feature target's product. */
export const windowsFeatureTargetProductValue = (product: string): string =>
  normalizeWindowsProduct(product) === "windows 11"
    ? "Windows 11"
    : normalizeWindowsProduct(product) === "windows 10"
      ? "Windows 10"
      : product.trim();

/**
 * Windows Update for Business CSP nodes.
 *
 * Feature updates use `TargetReleaseVersion` + `ProductVersion`, the pair
 * Microsoft documents for pinning a release. Driver updates can only be
 * included or excluded over MDM (`ExcludeWUDriversInQualityUpdate`); per-driver
 * approval is a Windows Update for Business service feature, not a CSP, and the
 * capability table says so.
 *
 * An expedited window zeroes the quality deferral, deadline grace and pause.
 * Windows has no CSP that targets one KB, so the KB id is recorded for audit
 * and the operator sees that the whole Windows ring is accelerated while the
 * window is open.
 */
export const windowsOsUpdatePolicyNodes = (
  rule: OsPolicyRule | null | undefined,
  settings?: WindowsUpdateSettings | null,
  now: Date = new Date(),
): ReadonlyArray<WindowsOsUpdateNode> => {
  if (!rule || rule.enforcement !== "enforce") return [];

  const nodes = new Map<string, WindowsOsUpdateNode>();
  const set = (omaUri: string, value: string, format: "int" | "chr") =>
    nodes.set(omaUri, { omaUri, value, format });

  // 2 = auto install and schedule restart. Without this the deferral and
  // deadline below have nothing to apply to.
  set("./Device/Vendor/MSFT/Policy/Config/Update/AllowAutoUpdate", "2", "int");

  const active = settings ?? null;

  const qualityDeferralDays = active
    ? clampInt(active.qualityDeferralDays, 0, 30)
    : clampInt(rule.deferralDays, 0, 30);
  const featureDeferralDays = active
    ? clampInt(active.featureDeferralDays, 0, 365)
    : clampInt(rule.deferralDays, 0, 365);

  if (qualityDeferralDays > 0)
    set(
      "./Device/Vendor/MSFT/Policy/Config/Update/DeferQualityUpdatesPeriodInDays",
      String(qualityDeferralDays),
      "int",
    );

  if (featureDeferralDays > 0)
    set(
      "./Device/Vendor/MSFT/Policy/Config/Update/DeferFeatureUpdatesPeriodInDays",
      String(featureDeferralDays),
      "int",
    );

  const qualityDeadline = active
    ? clampInt(active.qualityDeadlineDays, 0, 30)
    : qualityDeferralDays;

  if (qualityDeadline > 0)
    set(
      "./Device/Vendor/MSFT/Policy/Config/Update/ConfigureDeadlineForQualityUpdates",
      String(qualityDeadline),
      "int",
    );

  const featureDeadline = active ? clampInt(active.featureDeadlineDays, 0, 30) : 0;

  if (featureDeadline > 0) {
    set(
      "./Device/Vendor/MSFT/Policy/Config/Update/ConfigureDeadlineForFeatureUpdates",
      String(featureDeadline),
      "int",
    );
    set(
      "./Device/Vendor/MSFT/Policy/Config/Update/ConfigureDeadlineGracePeriodForFeatureUpdates",
      String(active ? clampInt(active.featureGraceDays, 0, 7) : clampInt(rule.deferralDays, 0, 7)),
      "int",
    );
  }

  if (qualityDeferralDays > 0 || (active && active.qualityDeadlineDays > 0)) {
    set(
      "./Device/Vendor/MSFT/Policy/Config/Update/ConfigureDeadlineGracePeriod",
      String(active ? clampInt(active.qualityGraceDays, 0, 7) : clampInt(rule.deferralDays, 0, 7)),
      "int",
    );
  }

  if (active) {
    // Pause quality updates until the configured instant. Setting 0 when the
    // pause has expired is deliberate: it unpauses a device that saw the
    // earlier node instead of leaving it paused until Windows' own 35-day cap.
    if (active.qualityPauseUntil) {
      if (active.qualityPauseUntil > now) {
        set("./Device/Vendor/MSFT/Policy/Config/Update/PauseQualityUpdates", "1", "int");
        set(
          "./Device/Vendor/MSFT/Policy/Config/Update/PauseQualityUpdatesStartTime",
          formatAppleLocalDateTime(now).slice(0, 10),
          "chr",
        );
      } else {
        set("./Device/Vendor/MSFT/Policy/Config/Update/PauseQualityUpdates", "0", "int");
      }
    }

    const featurePauseUntil = active.featurePauseUntil ?? active.featureRolloutStartAt;

    if (featurePauseUntil) {
      if (featurePauseUntil > now) {
        set("./Device/Vendor/MSFT/Policy/Config/Update/PauseFeatureUpdates", "1", "int");
        set(
          "./Device/Vendor/MSFT/Policy/Config/Update/PauseFeatureUpdatesStartTime",
          formatAppleLocalDateTime(now).slice(0, 10),
          "chr",
        );
      } else if (active.featurePauseUntil || active.featureRolloutStartAt) {
        set("./Device/Vendor/MSFT/Policy/Config/Update/PauseFeatureUpdates", "0", "int");
      }
    }

    if (active.featureTargetVersion && active.featureTargetProduct) {
      set(
        "./Device/Vendor/MSFT/Policy/Config/Update/TargetReleaseVersion",
        active.featureTargetVersion,
        "chr",
      );
      set(
        "./Device/Vendor/MSFT/Policy/Config/Update/ProductVersion",
        windowsFeatureTargetProductValue(active.featureTargetProduct),
        "chr",
      );
    }

    set(
      "./Device/Vendor/MSFT/Policy/Config/Update/ExcludeWUDriversInQualityUpdate",
      active.driverMode === "defer" ? "1" : "0",
      "int",
    );

    if (active.expedite && active.expedite.startsAt <= now && now < active.expedite.endsAt) {
      set("./Device/Vendor/MSFT/Policy/Config/Update/DeferQualityUpdatesPeriodInDays", "0", "int");
      set(
        "./Device/Vendor/MSFT/Policy/Config/Update/ConfigureDeadlineForQualityUpdates",
        String(clampInt(active.expedite.deadlineDays, 0, 30)),
        "int",
      );
      set("./Device/Vendor/MSFT/Policy/Config/Update/ConfigureDeadlineGracePeriod", "0", "int");
      set("./Device/Vendor/MSFT/Policy/Config/Update/PauseQualityUpdates", "0", "int");
    }
  }

  return [...nodes.values()];
};
/**
 * Android Management API `systemUpdate` policy generated from a rule.
 *
 * Google's policy supports AUTO, WINDOWED and POSTPONE. Only AUTO is an honest
 * representation of "install updates automatically"; POSTPONE would suppress
 * updates indefinitely and WINDOWED needs a daily maintenance window the tenant
 * policy does not collect.
 */
export const androidSystemUpdatePolicy = (
  rule: OsPolicyRule | null | undefined,
): { readonly type: "AUTO" } | null => (rule?.enforcement === "enforce" ? { type: "AUTO" } : null);

/** Stable configuration kind used when the Android policy is compiled. */
export const ANDROID_OS_UPDATE_CONFIGURATION_KIND = "mttx.android.policy.osUpdate";

/** Apple `ScheduleOSUpdate` install actions, in the order the UI lists them. */
export const APPLE_OS_UPDATE_INSTALL_ACTIONS = [
  "Default",
  "InstallASAP",
  "InstallLater",
  "NotifyOnly",
  "InstallForceRestart",
] as const;

export const AppleOsUpdateInstallAction = Schema.Literals(APPLE_OS_UPDATE_INSTALL_ACTIONS);

export type AppleOsUpdateInstallAction = typeof AppleOsUpdateInstallAction.Type;

/**
 * Build the payload for Apple's `ScheduleOSUpdate` command.
 *
 * Apple has no absolute-deadline key: `InstallLater` plus `MaxUserDeferrals`
 * is the closest supported shape. A deadline is therefore converted into a
 * bounded deferral count, and the UI states that the command runs on the next
 * check-in rather than at the exact timestamp.
 */
export type AppleOsUpdateEntry = {
  InstallAction: AppleOsUpdateInstallAction;
  ProductKey?: string;
  MaxUserDeferrals?: number;
};

export type AppleScheduleOsUpdatePayload = {
  readonly Updates: ReadonlyArray<AppleOsUpdateEntry>;
};

export const appleScheduleOsUpdatePayload = (input: {
  readonly installAction?: AppleOsUpdateInstallAction;
  readonly productKey?: string | null;
  /** Absolute deadline; converted into at most one deferral per day. */
  readonly deadline?: Date | null;
  readonly now?: Date;
}): AppleScheduleOsUpdatePayload => {
  const installAction = input.installAction ?? "InstallASAP";
  const productKey = input.productKey?.trim();

  const entry: AppleOsUpdateEntry = { InstallAction: installAction };

  if (productKey) entry.ProductKey = productKey;

  if (installAction === "InstallLater" && input.deadline) {
    const now = input.now ?? new Date();
    const remainingMs = input.deadline.getTime() - now.getTime();

    // Apple treats MaxUserDeferrals as a count of user postponements. One per
    // day is the closest correspondence to a deadline; clamp to Apple's range.
    const days = Math.ceil(remainingMs / DAY_MS);
    const deferrals = Number.isFinite(days) ? Math.min(Math.max(days, 1), 100) : 1;

    entry.MaxUserDeferrals = deferrals;
  }

  return { Updates: [entry] };
};

/** Apple's DDM software-update enforcement declaration type. */
export const APPLE_SOFTWARE_UPDATE_ENFORCEMENT_TYPE =
  "com.apple.configuration.softwareupdate.enforcement.specific";

export type AppleSoftwareUpdateEnforcementDeclaration = {
  readonly Type: typeof APPLE_SOFTWARE_UPDATE_ENFORCEMENT_TYPE;
  readonly Payload: {
    readonly TargetOSVersion: string;
    /** `yyyy-mm-ddThh:mm:ss`; Apple treats it as the device's local time. */
    readonly TargetLocalDateTime: string;
    readonly DetailsURL?: string;
  };
};

/**
 * Format a date as Apple's `TargetLocalDateTime`.
 *
 * Apple's schema is derived from RFC 3339 but deliberately omits the zone and
 * fractional seconds. Mattrax sends the UTC wall clock; Apple force-installs at
 * that local time on the device, so a device outside UTC may see the deadline
 * shifted by its offset. This is documented as a gap rather than guessed at,
 * because a tenant device time zone is not reported.
 */
export const formatAppleLocalDateTime = (value: Date): string => value.toISOString().slice(0, 19);

/**
 * Compile a tenant rule into Apple's software-update enforcement declaration.
 *
 * The minimum is the target OS version and the deferral deadline (or the time
 * the rule was saved when there is no deferral) is the force-install time.
 * `null` means "this rule does not deliver a declaration": `warn`/`off` rules
 * and rules without a minimum change no device.
 *
 * Apple only installs a version its servers still publish, and it cannot
 * express a supplemental update on top of another base version. Mattrax has no
 * GDMF feed for iOS/iPadOS, so those are documented limitations rather than
 * silently retargeted to "latest".
 */
export const appleSoftwareUpdateEnforcementDeclaration = (
  rule: OsPolicyRule | null | undefined,
  options: { readonly detailsUrl?: string | null } = {},
): AppleSoftwareUpdateEnforcementDeclaration | null => {
  if (!rule || rule.enforcement !== "enforce") return null;

  const minimum = effectiveOsMinimumVersion(rule);

  if (!minimum) return null;

  const deadline = osPolicyDeferralEndsAt(rule) ?? rule.updatedAt;

  const payload: AppleSoftwareUpdateEnforcementDeclaration["Payload"] = {
    TargetOSVersion: minimum,
    TargetLocalDateTime: formatAppleLocalDateTime(deadline),
  };

  const detailsUrl = options.detailsUrl?.trim();

  return {
    Type: APPLE_SOFTWARE_UPDATE_ENFORCEMENT_TYPE,
    Payload: detailsUrl ? { ...payload, DetailsURL: detailsUrl } : payload,
  };
};
/** The capability table in the shape the API returns. */
export const OsPolicyCapabilitySchema = Schema.Struct({
  platform: OsPolicyPlatform,
  minimumVersionEnforced: Schema.Boolean,
  deferralEnforced: Schema.Boolean,
  automatic: Schema.Boolean,
  mechanism: Schema.Literals([
    "ddm-software-update",
    "schedule-os-update",
    "windows-update-ring",
    "android-system-update",
  ]),
  description: Schema.String,
  limitation: Schema.String,
});

/** One platform's saved rule plus what the platform can actually enforce. */
export const TenantOsPolicyPlatform = Schema.Struct({
  platform: OsPolicyPlatform,
  minimumVersion: Schema.NullOr(Schema.String),
  enforcement: OsEnforcementMode,
  deferralDays: Schema.Finite,
  /** Null when the platform has never been configured. */
  updatedAt: Schema.NullOr(Schema.String),
  deferralEndsAt: Schema.NullOr(Schema.String),
  capability: OsPolicyCapabilitySchema,
});

export type TenantOsPolicyPlatform = typeof TenantOsPolicyPlatform.Type;

export const TenantOsPolicyResponse = Schema.Struct({
  platforms: Schema.Array(TenantOsPolicyPlatform),
});

export type TenantOsPolicyResponse = typeof TenantOsPolicyResponse.Type;

/** A partial update: omitted fields keep their stored value. */
export const UpdateTenantOsPolicyEntry = Schema.Struct({
  platform: OsPolicyPlatform,
  minimumVersion: Schema.optional(Schema.NullOr(Schema.String)),
  enforcement: Schema.optional(OsEnforcementMode),
  deferralDays: Schema.optional(Schema.Finite),
});

export type UpdateTenantOsPolicyEntry = typeof UpdateTenantOsPolicyEntry.Type;

export const UpdateTenantOsPolicyRequest = Schema.Struct({
  platforms: Schema.Array(UpdateTenantOsPolicyEntry),
});

export type UpdateTenantOsPolicyRequest = typeof UpdateTenantOsPolicyRequest.Type;

/** What Windows can and cannot express for feature, driver and expedite policy. */
export const WindowsUpdateCapabilitySchema = Schema.Struct({
  /** `TargetReleaseVersion` + `ProductVersion` are available. */
  featureTarget: Schema.Boolean,
  /** `PauseFeatureUpdates` can hold a rollout until a date. */
  featureRollout: Schema.Boolean,
  /** Quality updates can be paused for up to 35 days. */
  qualityPause: Schema.Boolean,
  /** Drivers can be included or excluded from quality updates. */
  driverPolicy: Schema.Literals(["include-or-exclude"]),
  /** Per-driver approval needs the Windows Update for Business service. */
  driverApproval: Schema.Boolean,
  /** Windows MDM can accelerate the quality ring, but cannot target one KB. */
  expedite: Schema.Literals(["fleet-wide", "per-kb"]),
  /** False: the delivery is OMA-DM CSP, not a Microsoft Graph call. */
  graphDeploymentService: Schema.Boolean,
  description: Schema.String,
  limitation: Schema.String,
});

export type WindowsUpdateCapability = typeof WindowsUpdateCapabilitySchema.Type;

export const WINDOWS_UPDATE_CAPABILITY: WindowsUpdateCapability = {
  featureTarget: true,
  featureRollout: true,
  qualityPause: true,
  driverPolicy: "include-or-exclude",
  driverApproval: false,
  expedite: "fleet-wide",
  graphDeploymentService: false,
  description:
    "Windows Update for Business CSP nodes are delivered on the next check-in: quality and feature deferrals and deadlines, a feature target (TargetReleaseVersion + ProductVersion), driver inclusion or exclusion, pauses, and a bounded expedited-quality window.",
  limitation:
    "Windows has no OMA-DM setting for per-driver approval or per-KB expediting. Those are Microsoft Graph Windows Update for Business deployment-service features, which Mattrax does not call. An expedite accelerates the whole Windows quality ring for its window. Windows also has no minimum-version CSP, so the tenant minimum remains a compliance check.",
};

/** API shape for Windows Update settings. Dates are ISO strings or null. */
export const WindowsUpdateSettingsSchema = Schema.Struct({
  qualityDeferralDays: Schema.Finite,
  qualityDeadlineDays: Schema.Finite,
  qualityGraceDays: Schema.Finite,
  qualityPauseUntil: Schema.NullOr(Schema.String),
  featureTargetVersion: Schema.NullOr(Schema.String),
  featureTargetProduct: Schema.NullOr(Schema.String),
  featureDeferralDays: Schema.Finite,
  featureDeadlineDays: Schema.Finite,
  featureGraceDays: Schema.Finite,
  featureRolloutStartAt: Schema.NullOr(Schema.String),
  featurePauseUntil: Schema.NullOr(Schema.String),
  driverMode: Schema.Literals(WINDOWS_DRIVER_POLICIES),
  expediteKbId: Schema.NullOr(Schema.String),
  expediteStartsAt: Schema.NullOr(Schema.String),
  expediteEndsAt: Schema.NullOr(Schema.String),
  expediteDeadlineDays: Schema.NullOr(Schema.Finite),
});

export type WindowsUpdateSettingsPayload = typeof WindowsUpdateSettingsSchema.Type;

/** One effective ring's feature-target progress, grouped for the settings card. */
export const WindowsFeatureTargetRingSchema = Schema.Struct({
  source: Schema.Literals(["default", "scoped"]),
  /** Null for the tenant default ring. */
  policyId: Schema.NullOr(Schema.String),
  policyName: Schema.NullOr(Schema.String),
  priority: Schema.NullOr(Schema.Finite),
  targetVersion: Schema.String,
  targetProduct: Schema.NullOr(Schema.String),
  minimumBuild: Schema.NullOr(Schema.String),
  reached: Schema.Finite,
  below: Schema.Finite,
  unknown: Schema.Finite,
  versions: Schema.Array(
    Schema.Struct({
      version: Schema.NullOr(Schema.String),
      status: Schema.Literals(["reached", "below", "unknown"]),
      count: Schema.Finite,
    }),
  ),
});

export type WindowsFeatureTargetRing = typeof WindowsFeatureTargetRingSchema.Type;

export const WindowsUpdatePolicyResponse = Schema.Struct({
  settings: WindowsUpdateSettingsSchema,
  updatedAt: Schema.NullOr(Schema.String),
  applies: Schema.Boolean,
  capability: WindowsUpdateCapabilitySchema,
  /** Progress for the tenant default ring only, among devices it still owns. */
  featureTarget: Schema.NullOr(
    Schema.Struct({
      targetVersion: Schema.String,
      targetProduct: Schema.NullOr(Schema.String),
      minimumBuild: Schema.NullOr(Schema.String),
      reached: Schema.Finite,
      below: Schema.Finite,
      unknown: Schema.Finite,
    }),
  ),
  /** One entry per effective ring that pins a feature target. */
  featureTargets: Schema.Array(WindowsFeatureTargetRingSchema),
});

export type WindowsUpdatePolicyResponse = typeof WindowsUpdatePolicyResponse.Type;

export const UpdateWindowsUpdatePolicyRequest = WindowsUpdateSettingsSchema;

export type UpdateWindowsUpdatePolicyRequest = typeof UpdateWindowsUpdatePolicyRequest.Type;

/** Policy configuration kind for a scoped Windows update ring. */
export const WINDOWS_UPDATE_CONFIGURATION_KIND = "mttx.windows.update";

/**
 * Parse a scoped Windows update ring stored as a policy configuration.
 *
 * The policy engine has already applied group/device assignment and priority;
 * this helper only turns the winning configuration's JSON into the same
 * settings shape the tenant default uses. Invalid data is ignored so a
 * malformed policy cannot delete the default ring.
 */
export const windowsUpdateSettingsFromConfiguration = (
  data: unknown,
): WindowsUpdateSettings | null => {
  const payload = Option.getOrUndefined(
    Schema.decodeUnknownOption(WindowsUpdateSettingsSchema)(data),
  );

  if (!payload) return null;

  const settings = windowsUpdateSettingsFromPayload(payload);

  if (!settings) return null;

  // An expedite window that has ended is normal once its dates pass; delivery
  // simply stops expediting. Only reject a payload whose structure can never
  // be delivered, otherwise a valid ring would disappear on the day the window
  // closed.
  return windowsUpdatePolicyProblem(settings, new Date(), { allowPastExpedite: true })
    ? null
    : settings;
};

/** Pick the first resolved scoped ring, or fall back to the tenant default. */
export const resolveWindowsUpdateSettings = (
  defaults: WindowsUpdateSettings,
  configurations: ReadonlyArray<{ readonly kind: string; readonly data?: unknown }>,
): WindowsUpdateSettings => {
  for (const configuration of configurations) {
    if (configuration.kind !== WINDOWS_UPDATE_CONFIGURATION_KIND) continue;

    const settings = windowsUpdateSettingsFromConfiguration(configuration.data);

    if (settings) return settings;
  }

  return defaults;
};

/** Turn an API payload into the domain shape, rejecting unparseable dates. */
export const windowsUpdateSettingsFromPayload = (
  payload: WindowsUpdateSettingsPayload,
): WindowsUpdateSettings | undefined => {
  const date = (value: string | null): Date | null | undefined => {
    if (!value) return null;

    const parsed = new Date(value);

    return Number.isFinite(parsed.getTime()) ? parsed : undefined;
  };

  const qualityPauseUntil = date(payload.qualityPauseUntil);
  const featureRolloutStartAt = date(payload.featureRolloutStartAt);
  const featurePauseUntil = date(payload.featurePauseUntil);
  const expediteStartsAt = date(payload.expediteStartsAt);
  const expediteEndsAt = date(payload.expediteEndsAt);

  if (
    qualityPauseUntil === undefined ||
    featureRolloutStartAt === undefined ||
    featurePauseUntil === undefined ||
    expediteStartsAt === undefined ||
    expediteEndsAt === undefined
  )
    return undefined;

  return {
    qualityDeferralDays: clampInt(payload.qualityDeferralDays, 0, 30),
    qualityDeadlineDays: clampInt(payload.qualityDeadlineDays, 0, 30),
    qualityGraceDays: clampInt(payload.qualityGraceDays, 0, 7),
    qualityPauseUntil,
    featureTargetVersion: payload.featureTargetVersion?.trim() || null,
    featureTargetProduct: payload.featureTargetProduct?.trim() || null,
    featureDeferralDays: clampInt(payload.featureDeferralDays, 0, 365),
    featureDeadlineDays: clampInt(payload.featureDeadlineDays, 0, 30),
    featureGraceDays: clampInt(payload.featureGraceDays, 0, 7),
    featureRolloutStartAt,
    featurePauseUntil,
    driverMode: payload.driverMode,
    expedite:
      payload.expediteKbId && expediteStartsAt && expediteEndsAt
        ? {
            kbId: payload.expediteKbId.trim(),
            startsAt: expediteStartsAt,
            endsAt: expediteEndsAt,
            deadlineDays: clampInt(payload.expediteDeadlineDays ?? 0, 0, 30),
          }
        : null,
  };
};

/** Domain settings to the wire shape. */
export const windowsUpdateSettingsPayload = (
  settings: WindowsUpdateSettings,
): WindowsUpdateSettingsPayload => ({
  qualityDeferralDays: settings.qualityDeferralDays,
  qualityDeadlineDays: settings.qualityDeadlineDays,
  qualityGraceDays: settings.qualityGraceDays,
  qualityPauseUntil: settings.qualityPauseUntil?.toISOString() ?? null,
  featureTargetVersion: settings.featureTargetVersion,
  featureTargetProduct: settings.featureTargetProduct,
  featureDeferralDays: settings.featureDeferralDays,
  featureDeadlineDays: settings.featureDeadlineDays,
  featureGraceDays: settings.featureGraceDays,
  featureRolloutStartAt: settings.featureRolloutStartAt?.toISOString() ?? null,
  featurePauseUntil: settings.featurePauseUntil?.toISOString() ?? null,
  driverMode: settings.driverMode,
  expediteKbId: settings.expedite?.kbId ?? null,
  expediteStartsAt: settings.expedite?.startsAt.toISOString() ?? null,
  expediteEndsAt: settings.expedite?.endsAt.toISOString() ?? null,
  expediteDeadlineDays: settings.expedite?.deadlineDays ?? null,
});

export const OsVersionBucket = Schema.Struct({
  /** Null is the bucket for devices that have not reported a version. */
  version: Schema.NullOr(Schema.String),
  count: Schema.Finite,
  status: OsComplianceStatus,
  reason: OsComplianceReason,
});

export type OsVersionBucket = typeof OsVersionBucket.Type;

export const OsComplianceCountsSchema = Schema.Struct({
  total: Schema.Finite,
  compliant: Schema.Finite,
  updateAvailable: Schema.Finite,
  belowMinimum: Schema.Finite,
  deferred: Schema.Finite,
  unknown: Schema.Finite,
  enforcedBelowMinimum: Schema.Finite,
});

/** One device in the bounded "who is behind" list. */
export const OsBehindDevice = Schema.Struct({
  id: Schema.String,
  name: Schema.String,
  status: OsComplianceStatus,
  reason: OsComplianceReason,
  currentVersion: Schema.NullOr(Schema.String),
  targetVersion: Schema.NullOr(Schema.String),
  deferralEndsAt: Schema.NullOr(Schema.String),
  lastSeenAt: Schema.NullOr(Schema.String),
  /** `softwareupdate.pending-version.os-version` reported by DDM. */
  pendingVersion: Schema.NullOr(Schema.String),
  /** `softwareupdate.install-state` reported by DDM. */
  installState: Schema.NullOr(Schema.String),
  /** How Apply update actually reaches this device; null for non-Apple. */
  updateMechanism: Schema.NullOr(Schema.Literals(["ddm-software-update", "schedule-os-update"])),
});

export type OsBehindDevice = typeof OsBehindDevice.Type;

export const OsFleetPlatform = Schema.Struct({
  platform: OsPolicyPlatform,
  /** True when devices on this platform follow more than one rule. */
  mixed: Schema.Boolean,
  minimumVersion: Schema.NullOr(Schema.String),
  enforcement: OsEnforcementMode,
  deferralEndsAt: Schema.NullOr(Schema.String),
  capability: OsPolicyCapabilitySchema,
  counts: OsComplianceCountsSchema,
  /** Distribution by reported version, newest first. */
  versions: Schema.Array(OsVersionBucket),
  /** Worst-first, bounded; `behindTruncated` says whether more exist. */
  behind: Schema.Array(OsBehindDevice),
  behindTruncated: Schema.Boolean,
});

export type OsFleetPlatform = typeof OsFleetPlatform.Type;

/**
 * Apple families Mattrax deliberately does not manage OS updates for.
 *
 * They are reported separately instead of being dropped: an operator must be
 * able to see that a tvOS/watchOS/visionOS device exists and is excluded, not
 * assume the fleet view covers it.
 */
export const OsUnsupportedFleet = Schema.Struct({
  total: Schema.Finite,
  byFamily: Schema.Array(
    Schema.Struct({
      family: Schema.String,
      count: Schema.Finite,
    }),
  ),
});

export type OsUnsupportedFleet = typeof OsUnsupportedFleet.Type;

export const OsFleetResponse = Schema.Struct({
  generatedAt: Schema.String,
  feed: SoftwareUpdateFeedInfo,
  totals: OsComplianceCountsSchema,
  unsupported: OsUnsupportedFleet,
  platforms: Schema.Array(OsFleetPlatform),
});

export type OsFleetResponse = typeof OsFleetResponse.Type;
