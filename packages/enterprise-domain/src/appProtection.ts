import { Option, Schema } from "effect";

/**
 * App protection (MAM) for personally-owned devices.
 *
 * Mattrax has no app SDK, so the enforceable subset is the one the platform's
 * own management channel provides for managed apps:
 *
 * - Android: the work profile can require a separate work lock and can block
 *   copy/paste and intents between the work and personal profiles.
 * - Apple: a User Enrollment device can stop managed apps opening documents in
 *   personal apps, and can extend the managed open-in restrictions to the
 *   pasteboard. iOS has no per-app PIN, app-level encryption key or save-as
 *   switch without an app SDK.
 * - Windows: MAM needs Intune or a wrapped app. The OMA-DM channel cannot
 *   protect data inside an app, so nothing is delivered.
 *
 * This module owns the shared policy shape and the per-platform projections so
 * the dashboard, the Apple profile compiler and the Android policy compiler
 * cannot drift apart.
 */

/** Configuration kind carrying one policy's app protection settings. */
export const APP_PROTECTION_CONFIGURATION_KIND = "mttx.appProtection";

export const AppProtectionPlatform = Schema.Literals(["apple", "android", "windows"]);

export type AppProtectionPlatform = typeof AppProtectionPlatform.Type;

export const AppProtectionFeature = Schema.Literals([
  "blockCopyPaste",
  "blockSaveAs",
  "requireWorkProfileLock",
  "encryptWorkData",
]);

export type AppProtectionFeature = typeof AppProtectionFeature.Type;

export const APP_PROTECTION_FEATURES: ReadonlyArray<AppProtectionFeature> = [
  "blockCopyPaste",
  "blockSaveAs",
  "requireWorkProfileLock",
  "encryptWorkData",
];

/**
 * The settings a tenant can turn on for a BYOD policy. Every field is optional
 * so a configuration only states the choices the operator made; a missing field
 * is "leave the platform default alone", never "turn the protection off".
 */
export const AppProtectionPolicy = Schema.Struct({
  /** Work content cannot be copied or pasted into personal apps. */
  blockCopyPaste: Schema.optional(Schema.Boolean),
  /** Documents in managed apps cannot be opened, saved or shared outside them. */
  blockSaveAs: Schema.optional(Schema.Boolean),
  /** Require a PIN/biometric lock before work apps can be opened. */
  requireWorkProfileLock: Schema.optional(Schema.Boolean),
  /** Require the work data to be stored encrypted. */
  encryptWorkData: Schema.optional(Schema.Boolean),
});

export type AppProtectionPolicy = typeof AppProtectionPolicy.Type;

/** Decode a stored payload, tolerating older or hand-written shapes. */
export const parseAppProtectionPolicy = (value: unknown): AppProtectionPolicy | undefined =>
  Option.getOrUndefined(Schema.decodeUnknownOption(AppProtectionPolicy)(value));

/** Whether at least one protection is requested. */
export const appProtectionEnabled = (policy: AppProtectionPolicy): boolean =>
  APP_PROTECTION_FEATURES.some((feature) => policy[feature] === true);

export const APP_PROTECTION_FEATURE_LABELS: Record<AppProtectionFeature, string> = {
  blockCopyPaste: "Block copy/paste into personal apps",
  blockSaveAs: "Block save-as and open-in to personal apps",
  requireWorkProfileLock: "Require a work profile lock (PIN or biometrics)",
  encryptWorkData: "Require encrypted work data",
};

export const APP_PROTECTION_FEATURE_DESCRIPTIONS: Record<AppProtectionFeature, string> = {
  blockCopyPaste:
    "Stops text and files moving from a managed work app into a personal app. On Apple this uses the managed pasteboard restriction.",
  blockSaveAs:
    "Keeps documents inside managed apps, so they cannot be saved or shared into personal storage or personal apps.",
  requireWorkProfileLock:
    "Requires a separate lock for work. On Android this is the work profile lock; Apple has no per-app PIN or biometric gate without an app SDK.",
  encryptWorkData:
    "Requires the work data to be encrypted at rest. Modern Android and Apple devices already encrypt their storage; the setting makes the requirement explicit where the platform exposes it.",
};

export type AppProtectionSupportStatus = "supported" | "inherent" | "unsupported";

export type AppProtectionFeatureSupport = {
  readonly status: AppProtectionSupportStatus;
  /** Why a setting is not enforceable, or how an inherent protection works. */
  readonly reason?: string;
};

export type AppProtectionPlatformSupport = {
  readonly platform: AppProtectionPlatform;
  readonly label: string;
  /** One sentence the policy editor shows above the platform's settings. */
  readonly summary: string;
  readonly features: Readonly<Record<AppProtectionFeature, AppProtectionFeatureSupport>>;
};

const supported: AppProtectionFeatureSupport = { status: "supported" };

const unsupported = (reason: string): AppProtectionFeatureSupport => ({
  status: "unsupported",
  reason,
});

const inherent = (reason: string): AppProtectionFeatureSupport => ({ status: "inherent", reason });

/**
 * What each platform can actually enforce.
 *
 * `inherent` means the platform already provides the protection for managed
 * data, so the policy does not need to send a setting and the dashboard must
 * not claim credit for adding one.
 */
export const APP_PROTECTION_PLATFORM_SUPPORT: Record<
  AppProtectionPlatform,
  AppProtectionPlatformSupport
> = {
  apple: {
    platform: "apple",
    label: "Apple",
    summary:
      "User Enrollment keeps managed apps and their data separate from personal apps. Mattrax can stop managed apps opening documents or pasting into personal apps; an app PIN, save-as switch and app-level encryption need an app SDK that Mattrax does not ship.",
    features: {
      blockCopyPaste: supported,
      blockSaveAs: supported,
      requireWorkProfileLock: unsupported(
        "iOS has no MDM-enforced per-app PIN or biometric gate. A device passcode belongs to the person and cannot be forced on a BYOD enrollment; this needs an app SDK with app-level authentication.",
      ),
      encryptWorkData: inherent(
        "iOS encrypts managed app data at rest under the user's passcode, and User Enrollment gives it a key the organisation can remove. MDM cannot add a separate app-level encryption key.",
      ),
    },
  },
  android: {
    platform: "android",
    label: "Android",
    summary:
      "A personally-owned Android device is managed through its work profile. The work profile can have its own lock, and copy/paste and file sharing between the work and personal profiles can be blocked.",
    features: {
      blockCopyPaste: supported,
      blockSaveAs: supported,
      requireWorkProfileLock: supported,
      encryptWorkData: supported,
    },
  },
  windows: {
    platform: "windows",
    label: "Windows",
    summary:
      "Windows app protection (MAM) requires Intune or an app SDK that wraps each application. Mattrax's Windows OMA-DM channel can manage the device but cannot protect data inside an app, so this policy delivers nothing to Windows.",
    features: {
      blockCopyPaste: unsupported(
        "Windows has no OMA-DM setting that blocks copy/paste inside an application. This needs Intune MAM or a wrapped app.",
      ),
      blockSaveAs: unsupported(
        "Windows has no OMA-DM setting that blocks save-as or app-to-app sharing. This needs Intune MAM or a wrapped app.",
      ),
      requireWorkProfileLock: unsupported(
        "Windows cannot gate an individual app behind a PIN or biometrics through OMA-DM. This needs Intune MAM or a wrapped app.",
      ),
      encryptWorkData: unsupported(
        "BitLocker protects the whole device, not only work data. Per-app encryption needs Intune MAM or a wrapped app.",
      ),
    },
  },
};

export const appProtectionPlatformSupport = (
  platform: AppProtectionPlatform,
): AppProtectionPlatformSupport => APP_PROTECTION_PLATFORM_SUPPORT[platform];

/** Whether a platform receives any setting from this policy. */
export const appProtectionPlatformConfigured = (
  platform: AppProtectionPlatform,
  policy: AppProtectionPolicy,
): boolean => {
  const support = APP_PROTECTION_PLATFORM_SUPPORT[platform];
  const enforceable = APP_PROTECTION_FEATURES.filter(
    (feature) => support.features[feature].status === "supported",
  );

  return enforceable.some((feature) => policy[feature] === true);
};

/**
 * Operator-facing reason a configuration cannot be saved. Undefined means it
 * is valid.
 */
export const appProtectionConfigurationProblem = (
  value: unknown,
  scope: "device" | "user" = "device",
): string | undefined => {
  if (!Schema.is(Schema.JsonObject)(value))
    return '"' + APP_PROTECTION_CONFIGURATION_KIND + '" must be an object of app protection settings';

  if (scope === "user")
    return "App protection is a device policy. Android has no per-user policy and Apple delivers it to the device; use device scope.";

  for (const feature of APP_PROTECTION_FEATURES) {
    const setting = value[feature];

    if (setting !== undefined && !Schema.is(Schema.Boolean)(setting))
      return '"' + APP_PROTECTION_CONFIGURATION_KIND + "." + feature + '" must be a boolean';
  }

  const policy = parseAppProtectionPolicy(value);

  if (!policy) return '"' + APP_PROTECTION_CONFIGURATION_KIND + '" is not a valid app protection policy';

  if (!appProtectionEnabled(policy))
    return "Turn on at least one app protection setting, or remove the configuration.";

  return undefined;
};

/**
 * The Apple payload keys this policy needs, or null when nothing in it applies
 * to Apple. Apple publishes these in `com.apple.applicationaccess`.
 */
export const appleAppProtectionPayload = (
  value: unknown,
): Record<string, Schema.Json> | null => {
  const policy = parseAppProtectionPolicy(value);

  if (!policy) return null;
  const blockCopyPaste = policy.blockCopyPaste === true;
  const blockSaveAs = policy.blockSaveAs === true;

  if (!blockCopyPaste && !blockSaveAs) return null;

  // Copy/paste control only takes effect when managed open-in is restricted in
  // both directions (Apple: requireManagedPasteboard extends the two
  // allowOpenFrom... restrictions to the pasteboard).
  return {
    allowOpenFromManagedToUnmanaged: false,
    ...(blockCopyPaste
      ? { allowOpenFromUnmanagedToManaged: false, requireManagedPasteboard: true }
      : {}),
  };
};

/**
 * The Android Management API policy fragment this policy needs, or null when
 * nothing in it applies to Android.
 *
 * AMAPI has no per-app data container: the work profile is the boundary, so
 * these are work-profile-wide settings. The fragment is merged after the
 * tenant's `mttx.android.policy.*` fragments so a dedicated app protection
 * policy wins for the same keys.
 */
export const androidAppProtectionPolicy = (
  value: unknown,
): Schema.JsonObject | null => {
  const policy = parseAppProtectionPolicy(value);

  if (!policy) return null;

  const crossProfilePolicies = {
    ...(policy.blockCopyPaste === true
      ? { crossProfileCopyPaste: "COPY_FROM_WORK_TO_PERSONAL_DISALLOWED" }
      : {}),
    ...(policy.blockSaveAs === true
      ? { crossProfileDataSharing: "CROSS_PROFILE_DATA_SHARING_DISALLOWED" }
      : {}),
  };

  const passwordRequirements = {
    // A separate work lock is the Android equivalent of an app PIN: the
    // person unlocks work before a work app opens, while the personal profile
    // keeps its own lock.
    ...(policy.requireWorkProfileLock === true
      ? {
          passwordScope: "SCOPE_PROFILE",
          unifiedLockSettings: "REQUIRE_SEPARATE_WORK_LOCK",
          passwordQuality: "SOMETHING",
        }
      : {}),
  };

  const fragment: Schema.JsonObject = {
    ...(Object.keys(crossProfilePolicies).length > 0 ? { crossProfilePolicies } : {}),
    ...(Object.keys(passwordRequirements).length > 0 ? { passwordRequirements } : {}),
    ...(policy.encryptWorkData === true
      ? { encryptionPolicy: "ENABLED_WITH_PASSWORD" }
      : {}),
  };

  return Object.keys(fragment).length > 0 ? fragment : null;
};

/** Human summary for the policy list card. */
export const describeAppProtection = (policy: AppProtectionPolicy): string => {
  const enabled = APP_PROTECTION_FEATURES.filter((feature) => policy[feature] === true);

  if (enabled.length === 0) return "No protections enabled";

  return enabled.map((feature) => APP_PROTECTION_FEATURE_LABELS[feature]).join(" · ");
};
