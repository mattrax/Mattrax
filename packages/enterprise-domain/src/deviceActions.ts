import { Schema } from "effect";
import { APP_PROTECTION_CONFIGURATION_KIND } from "./appProtection.js";
import { isMacOsDevice } from "./deviceHealth.js";
import { normalizeAppleDeviceName } from "./deviceInventory.js";
import {
  APPLE_SCHEDULE_OS_UPDATE_REMOVED_MAJOR,
  appleScheduleOsUpdateSupported,
} from "./osPolicy.js";
import {
  WINDOWS_BITLOCKER_ROTATION_MIN_BUILD,
  WINDOWS_DIAGNOSTICS_MIN_BUILD,
  WINDOWS_FRESH_START_MIN_BUILD,
  WINDOWS_LAPS_MIN_BUILD,
  windowsBitlockerRotationSupported,
  windowsBuildNumber,
  windowsDiagnosticsSupported,
  windowsFreshStartEditionSupported,
  windowsFreshStartSupported,
  windowsLapsSupported,
} from "./windowsSecurity.js";

/**
 * Remote actions a device can be asked to perform.
 *
 * `unenroll` is not part of the command endpoint because it has its own
 * lifecycle endpoint, but it is advertised alongside the command actions so a
 * dashboard can show the same capability-driven control set.
 */
export const DeviceActionName = Schema.Literals([
  "sync",
  "lock",
  "wipe",
  "return-to-service",
  "restart",
  "shutdown",
  "clear-passcode",
  "install-app",
  "collect-security-info",
  "refresh-applications",
  "collect-activation-lock-code",
  "rotate-filevault-key",
  "set-recovery-lock",
  "verify-recovery-lock",
  "start-lost-mode",
  "stop-lost-mode",
  "play-lost-mode-sound",
  "refresh-local-accounts",
  "rotate-local-admin-password",
  "reset-password",
  "clear-app-data",
  "request-device-info",
  "relinquish-ownership",
  "schedule-os-update",
  "set-device-name",
  "set-lock-screen-message",
  "fresh-start",
  "collect-diagnostics",
  "rotate-bitlocker-key",
  "selective-wipe",
  "unenroll",
]);

export type DeviceActionName = typeof DeviceActionName.Type;

/** Decode a stored `actions` array into the typed action union. */
export const DeviceActionNameList = Schema.Array(DeviceActionName);

/**
 * Actions that address one Apple user channel instead of the device.
 *
 * `sync` re-sends the user's APNs wake-up; `refresh-profiles` queues a
 * `ProfileList` on the user channel so the profiles installed for that user's
 * login context are reported back.
 */
export const AppleUserActionName = Schema.Literals(["sync", "refresh-profiles"]);

export type AppleUserActionName = typeof AppleUserActionName.Type;

export type AppleUserActionInput = {
  /** A push token and push magic are stored for this user channel. */
  readonly configured: boolean;
};

/**
 * The per-user actions a channel supports. A channel without push credentials
 * can still be queried when the user next checks in, but cannot be woken.
 */
export const appleUserAvailableActions = (
  input: AppleUserActionInput,
): ReadonlyArray<AppleUserActionName> => {
  const actions: Array<AppleUserActionName> = ["refresh-profiles"];

  if (input.configured) actions.unshift("sync");

  return actions;
};

export const appleUserSupportsAction = (
  input: AppleUserActionInput,
  action: AppleUserActionName,
): boolean => appleUserAvailableActions(input).includes(action);

const APPLE_ACTIONS: ReadonlyArray<DeviceActionName> = [
  "sync",
  "lock",
  "wipe",
  "return-to-service",
  "restart",
  "shutdown",
  "clear-passcode",
  "install-app",
  "collect-security-info",
  "refresh-applications",
  "collect-activation-lock-code",
  "rotate-filevault-key",
  "set-recovery-lock",
  "verify-recovery-lock",
  "schedule-os-update",
  "set-device-name",
  "set-lock-screen-message",
  "start-lost-mode",
  "stop-lost-mode",
  "play-lost-mode-sound",
  "refresh-local-accounts",
  "rotate-local-admin-password",
  "selective-wipe",
  "unenroll",
];

/**
 * Windows has no push channel: a command is picked up on the next SyncML poll,
 * so `sync` is deliberately absent. Wipe and restart are delivered as OMA-DM
 * `Exec` commands; unenroll uses `DMClient/Provider/{ProviderID}/Unenroll`.
 */
const WINDOWS_ACTIONS: ReadonlyArray<DeviceActionName> = [
  "wipe",
  "restart",
  "fresh-start",
  "collect-diagnostics",
  "rotate-bitlocker-key",
  "rotate-local-admin-password",
  "unenroll",
];

/**
 * Android Management API commands cover lock, wipe, reboot, lost mode,
 * password resets, clearing managed app data, device information requests and
 * relinquishing ownership. A policy sync is a real push to Google.
 *
 * `relinquish-ownership` is the Android spelling of unenrolment: Google removes
 * the work profile and the device leaves the enterprise. `unenroll` is still
 * accurate when Mattrax deletes the device resource outright.
 */
const ANDROID_ACTIONS: ReadonlyArray<DeviceActionName> = [
  "sync",
  "lock",
  "wipe",
  "restart",
  "start-lost-mode",
  "stop-lost-mode",
  "reset-password",
  "clear-app-data",
  "request-device-info",
  "relinquish-ownership",
  "selective-wipe",
];

/**
 * Capability tokens a device may report that name an action directly. Apple's
 * `management.client-capabilities` reports declarative-management features,
 * not remote commands, so this list only narrows the platform set when a
 * device explicitly advertises action capabilities (for example a future
 * platform or a compliance harness).
 */
const ACTION_CAPABILITIES: ReadonlyMap<string, DeviceActionName> = new Map([
  ["sync", "sync"],
  ["lock", "lock"],
  ["wipe", "wipe"],
  ["erase", "wipe"],
  ["return-to-service", "return-to-service"],
  ["returnToService", "return-to-service"],
  ["restart", "restart"],
  ["reboot", "restart"],
  ["shutdown", "shutdown"],
  ["clear-passcode", "clear-passcode"],
  ["install-app", "install-app"],
  ["install-application", "install-app"],
  ["collect-security-info", "collect-security-info"],
  ["security-info", "collect-security-info"],
  ["refresh-applications", "refresh-applications"],
  ["installed-application-list", "refresh-applications"],
  ["activation-lock-bypass-code", "collect-activation-lock-code"],
  ["collect-activation-lock-code", "collect-activation-lock-code"],
  ["rotate-filevault-key", "rotate-filevault-key"],
  ["set-recovery-lock", "set-recovery-lock"],
  ["verify-recovery-lock", "verify-recovery-lock"],
  ["schedule-os-update", "schedule-os-update"],
  ["os-update", "schedule-os-update"],
  ["set-device-name", "set-device-name"],
  ["device-name", "set-device-name"],
  ["rename", "set-device-name"],
  ["set-lock-screen-message", "set-lock-screen-message"],
  ["lock-screen-message", "set-lock-screen-message"],
  ["start-lost-mode", "start-lost-mode"],
  ["enable-lost-mode", "start-lost-mode"],
  ["stop-lost-mode", "stop-lost-mode"],
  ["disable-lost-mode", "stop-lost-mode"],
  ["play-lost-mode-sound", "play-lost-mode-sound"],
  ["refresh-local-accounts", "refresh-local-accounts"],
  ["user-list", "refresh-local-accounts"],
  ["rotate-local-admin-password", "rotate-local-admin-password"],
  ["set-auto-admin-password", "rotate-local-admin-password"],
  ["fresh-start", "fresh-start"],
  ["freshstart", "fresh-start"],
  ["cleanpc", "fresh-start"],
  ["collect-diagnostics", "collect-diagnostics"],
  ["diagnostics", "collect-diagnostics"],
  ["rotate-bitlocker-key", "rotate-bitlocker-key"],
  ["bitlocker-rotation", "rotate-bitlocker-key"],
  ["selective-wipe", "selective-wipe"],
  ["selectivewipe", "selective-wipe"],
  ["unenroll", "unenroll"],
]);

const normalizeToken = (value: string) => value.trim().toLowerCase().replaceAll("_", "-");

const capabilityTokens = (capabilities: Schema.Json | null | undefined): ReadonlySet<string> => {
  const tokens = new Set<string>();

  const add = (value: string) => {
    for (const part of value.split(",")) {
      const normalized = normalizeToken(part);

      if (normalized) tokens.add(normalized);
    }
  };

  const walk = (value: Schema.Json) => {
    if (Schema.is(Schema.String)(value)) {
      add(value);

      return;
    }

    if (Array.isArray(value)) {
      for (const entry of value) walk(entry);

      return;
    }

    if (Schema.is(Schema.JsonObject)(value)) {
      for (const entry of Object.values(value)) walk(entry);
    }
  };

  if (capabilities !== null && capabilities !== undefined) walk(capabilities);

  return tokens;
};

const platformActions = (proto: string | null | undefined): ReadonlyArray<DeviceActionName> => {
  switch (proto) {
    case "win":
      return WINDOWS_ACTIONS;
    case "android":
      return ANDROID_ACTIONS;
    case "apple":
      return APPLE_ACTIONS;
    default:
      return [];
  }
};

export type DeviceActionInput = {
  readonly proto?: string | null;
  readonly status?: string | null;
  /** Raw client capability list reported by the device, if any. */
  readonly capabilities?: Schema.Json | null;
  /** OS edition/version narrow commands that only newer releases support. */
  readonly osEdition?: string | null;
  readonly osVersion?: string | null;
  /** Windows build (for example `22631.3155`); falls back to `osVersion`. */
  readonly osBuild?: string | null;
  readonly model?: string | null;
  /** Windows security state used to advertise BitLocker actions. */
  readonly bitLockerEnabled?: boolean | null;
  readonly entraDeviceId?: string | null;
  readonly domainName?: string | null;
  /** True when an effective Windows LAPS policy applies to the device. */
  readonly windowsLapsConfigured?: boolean | null;
  /** Apple delivery path recorded on `device_apple`; legacy cannot use DDM. */
  readonly declarationMode?: "ddm" | "legacy" | null;
  /** Apple enrolment mode. User enrolment is BYOD and never supervised. */
  readonly enrollmentMode?: "device" | "user" | null;
  /**
   * Android Management API management mode (`DEVICE_OWNER`, `PROFILE_OWNER`).
   * Unknown or omitted values leave the action available so a stale report
   * cannot hide a valid control.
   */
  readonly managementMode?: string | null;
  /** Android ownership (`COMPANY_OWNED` / `PERSONALLY_OWNED`). */
  readonly ownership?: string | null;
  /**
   * Apple Lost Mode state from `device_apple`. `play-lost-mode-sound` is only
   * meaningful while the device is actually in Lost Mode; Apple rejects it
   * otherwise.
   */
  readonly lostModeEnabled?: boolean | null;
  /** GUID of the managed local administrator, reported by `UserList`. */
  readonly localAdminGuid?: string | null;
};

const majorOsVersion = (value: string | null | undefined): number | null => {
  const match = /^\s*(\d+)/.exec(value ?? "");

  if (!match) return null;
  const major = Number(match[1]);

  return Number.isFinite(major) ? major : null;
};

/**
 * Return to Service is an `EraseDevice` option on iOS/iPadOS 17+, tvOS 18+ and
 * visionOS 26+. Apple does not support it on macOS at all. An unknown version
 * stays advertised and the handler gives the precise error.
 */
/**
 * Apple only implements the LockScreenMessage command on supervised
 * iPhone/iPadOS devices. The command does not exist on macOS, tvOS or
 * visionOS, and Apple User Enrollment (BYOD) devices are not supervised.
 *
 * Supervision is not reported by Apple, so an Apple device whose OS family is
 * not identifiable (for example a fresh enrollment before its first inventory
 * report) stays eligible: rejecting it would hide a valid control, and the
 * device's command result is the authoritative confirmation.
 */
export const isAppleLockScreenMessageDevice = (input: DeviceActionInput): boolean => {
  if (input.proto !== "apple") return false;
  if (input.enrollmentMode === "user") return false;

  const identity = `${input.osEdition ?? ""} ${input.model ?? ""}`;

  if (/mac/i.test(identity)) return false;
  if (/tvos|apple\s*tv/i.test(identity)) return false;
  if (/visionos|apple\s*vision/i.test(identity)) return false;
  if (/watchos|audioos/i.test(identity)) return false;

  return true;
};

/**
 * Shared iPad settings are only meaningful on an iPad in a device (ADE)
 * enrollment. A User Enrollment is BYOD and never supervised, so it must never
 * receive the SharedDeviceConfiguration command or restrictions profile.
 *
 * Apple does not report the device's Shared iPad mode; the command is accepted
 * only when the device is actually in that mode. Matching the iPad identity,
 * iPadOS 13.4+ and a device enrollment is the strongest signal available
 * before delivery.
 */
export const isAppleSharedIpadSettingsDevice = (input: DeviceActionInput): boolean => {
  if (input.proto !== "apple") return false;
  if (input.enrollmentMode === "user") return false;

  const identity = `${input.osEdition ?? ""} ${input.model ?? ""}`;

  if (!/ipad/i.test(identity)) return false;

  // The Settings command and both timeouts require iPadOS 13.4. An unknown
  // version stays eligible, matching the rest of the action gates, but a
  // reported older version must never receive the command.
  const reported = /(?:ipados\s*)?(\d+(?:\.\d+)*)/i.exec(`${input.osEdition ?? ""} ${input.osVersion ?? ""}`);

  if (!reported) return true;

  const version = reported[1]!.split(".").map((part) => Number.parseInt(part, 10));

  return (version[0] ?? 0) > 13 || ((version[0] ?? 0) === 13 && (version[1] ?? 0) >= 4);
};

/**
 * Apple implements `EnableLostMode`, `DisableLostMode`, `PlayLostModeSound`
 * and `DeviceLocation` for supervised iPhone and iPadOS only. macOS, tvOS and
 * visionOS have no such commands, and an Apple User Enrollment (BYOD) device is
 * not supervised. Supervision itself is not reported by Apple, so an Apple
 * device whose OS family is not identifiable stays eligible; the device's
 * command result is the authoritative confirmation.
 */
export const isAppleLostModeDevice = (input: DeviceActionInput): boolean => {
  if (input.proto !== "apple") return false;
  if (input.enrollmentMode === "user") return false;

  const identity = `${input.osEdition ?? ""} ${input.model ?? ""}`;

  if (/mac/i.test(identity)) return false;
  if (/tvos|apple\s*tv/i.test(identity)) return false;
  if (/visionos|apple\s*vision|watchos|audioos/i.test(identity)) return false;

  return true;
};

/**
 * Apple's `Settings` command is implemented for supervised iOS, iPadOS and
 * macOS. watchOS, tvOS and visionOS have no rename command Mattrax can verify,
 * so they are not advertised even though they share the Apple transport.
 */
export const isAppleSetDeviceNameDevice = (input: DeviceActionInput): boolean => {
  if (input.proto !== "apple") return false;
  if (input.enrollmentMode === "user") return false;

  const identity = `${input.osEdition ?? ""} ${input.model ?? ""}`;
  const lower = identity.toLowerCase();

  if (/watchos|audioos|visionos|apple\s*vision|tvos|apple\s*tv/.test(lower)) return false;

  return isMacOsDevice(input) || /ios|ipados/.test(lower);
};

/** Longest Lost Mode message or footnote Mattrax sends. */
export const APPLE_LOST_MODE_MESSAGE_MAX_LENGTH = 500;

/** Longest phone number companion field; Apple does not document a limit. */
export const APPLE_LOST_MODE_PHONE_MAX_LENGTH = 64;

export type AppleLostModeDetails = {
  readonly message?: string;
  readonly phone?: string;
  readonly footnote?: string;
};

const normalizeLostModeText = (value: string | null | undefined): string | undefined => {
  const text = value?.replaceAll(/\r\n?/g, "\n").trim();

  return text ? text : undefined;
};

/**
 * Why a Lost Mode request cannot be sent, in operator-facing wording.
 * Undefined means the request is valid.
 */
export const appleLostModeProblem = (input: AppleLostModeDetails): string | undefined => {
  const message = normalizeLostModeText(input.message);
  const phone = normalizeLostModeText(input.phone);
  const footnote = normalizeLostModeText(input.footnote);

  // Apple requires at least one of Message and PhoneNumber.
  if (!message && !phone)
    return "Enter a message or a phone number. Apple requires at least one of them for Lost Mode.";

  if ((message?.length ?? 0) > APPLE_LOST_MODE_MESSAGE_MAX_LENGTH)
    return `The Lost Mode message must be at most ${APPLE_LOST_MODE_MESSAGE_MAX_LENGTH} characters.`;

  if ((footnote?.length ?? 0) > APPLE_LOST_MODE_MESSAGE_MAX_LENGTH)
    return `The Lost Mode footnote must be at most ${APPLE_LOST_MODE_MESSAGE_MAX_LENGTH} characters.`;

  if ((phone?.length ?? 0) > APPLE_LOST_MODE_PHONE_MAX_LENGTH)
    return `The Lost Mode phone number must be at most ${APPLE_LOST_MODE_PHONE_MAX_LENGTH} characters.`;

  return undefined;
};

/**
 * Apple's `EnableLostMode` payload. Only the keys with a value are sent:
 * `Footnote` is optional, and an empty string would be rendered on the lock
 * screen.
 */
export const appleLostModePayload = (input: AppleLostModeDetails) => {
  const message = normalizeLostModeText(input.message);
  const phone = normalizeLostModeText(input.phone);
  const footnote = normalizeLostModeText(input.footnote);

  return {
    ...(message ? { Message: message } : {}),
    ...(phone ? { PhoneNumber: phone } : {}),
    ...(footnote ? { Footnote: footnote } : {}),
  };
};

/**
 * Return to Service is an `EraseDevice` option on iOS/iPadOS 17+, tvOS 18+ and
 * visionOS 26+. Apple does not support it on macOS at all. An unknown version
 * stays advertised and the handler gives the precise error.
 */
const supportsReturnToService = (input: DeviceActionInput): boolean => {
  // Return to Service is an EraseDevice option. A User Enrollment (BYOD)
  // device must never be offered an erase-shaped action: selective wipe is the
  // only destructive control there.
  if (input.enrollmentMode === "user") return false;

  // Only exclude macOS when the device identifies as a Mac. An unknown Apple
  // device stays advertised; the command handler reports the precise limit.
  if (/mac/i.test(input.osEdition ?? "") || /mac/i.test(input.model ?? "")) return false;

  const major = majorOsVersion(input.osVersion);
  const edition = (input.osEdition ?? "").toLowerCase();

  if (major === null) return true;

  if (/tvos/.test(edition)) return major >= 18;

  if (/visionos/.test(edition)) return major >= 26;

  return major >= 17;
};

/**
 * Whether an Android Management API command is valid for the device's
 * management mode and ownership.
 *
 * Google reports both on the device resource. Unknown values (an older status
 * report, or a call site that did not load the Android row) leave the action
 * available rather than hiding a control the operator may need.
 */
/**
 * Whether a full erase is safe to offer. A personally-owned phone must never
 * show a control that erases the whole device: Android's work profile and an
 * Apple User Enrollment boundary both have a selective alternative.
 */
const fullWipeSupported = (input: DeviceActionInput): boolean => {
  if (input.proto === "apple") return input.enrollmentMode !== "user";

  // Fail closed: an Android device with no reported ownership is not known to
  // be company-owned, so it must not be offered a full erase.
  if (input.proto === "android")
    return input.ownership?.trim().toUpperCase() === "COMPANY_OWNED";

  return true;
};

/**
 * Selective wipe removes organisation data without erasing the personal
 * device: it deletes the Android work profile or retires an Apple User
 * Enrollment, which removes the managed apps and their data.
 *
 * Windows has no BYOD management channel, and a supervised Apple device leaves
 * management through Unenroll or Erase instead.
 */
export const selectiveWipeSupported = (input: DeviceActionInput): boolean => {
  if (input.proto === "apple") return input.enrollmentMode === "user";

  if (input.proto === "android") {
    const ownership = input.ownership?.trim().toUpperCase();
    const managementMode = input.managementMode?.trim().toUpperCase();

    // Deleting the work profile only makes sense on a personally-owned,
    // profile-owner device. Require both positively: an unknown mode is not
    // proof that a work profile exists, and a Device Owner (fully managed or
    // provisioned) has no work profile to delete.
    return ownership === "PERSONALLY_OWNED" && managementMode === "PROFILE_OWNER";
  }

  return false;
};

const androidActionSupported = (input: DeviceActionInput, action: DeviceActionName): boolean => {
  const ownership = input.ownership?.trim().toUpperCase();
  const managementMode = input.managementMode?.trim().toUpperCase();

  // A profile owner cannot reset the device password on a personally-owned
  // phone; Android only permits it on company-owned devices.
  if (action === "reset-password") return ownership !== "PERSONALLY_OWNED";

  // Relinquishing ownership removes the work profile and hands the device to
  // personal use. Google only supports it for company-owned work profiles, not
  // for fully managed devices and not for BYOD work profiles.
  if (action === "relinquish-ownership")
    return ownership !== "PERSONALLY_OWNED" && managementMode !== "DEVICE_OWNER";

  return true;
};

/**
 * The remote actions a specific device currently supports.
 *
 * Platform and enrollment status are the baseline. A device that reports
 * action capability tokens narrows that baseline, so an operator cannot queue
 * an action the device itself says it cannot run. Unenrollment is advertised
 * on every managed platform: Apple and Windows remove their management profile
 * and Android relinquishes ownership or deletes the device resource.
 *
 * This is a capability decision, not a permission decision: the caller still
 * enforces RBAC separately.
 */
export const deviceAvailableActions = (
  input: DeviceActionInput,
): ReadonlyArray<DeviceActionName> => {
  const status = input.status?.trim();

  const base = platformActions(input.proto)
    .filter((action) => action !== "return-to-service" || supportsReturnToService(input))
    // `ScheduleOSUpdate` is the explicit fallback where the DDM declaration
    // is unavailable; see `supportsScheduleOsUpdate`.
    .filter((action) => action !== "schedule-os-update" || appleScheduleOsUpdateSupported(input))
    // A BYOD phone is never offered a full erase: personal photos and apps
    // must survive. Selective wipe is the only destructive control there.
    .filter((action) => action !== "wipe" || fullWipeSupported(input))
    .filter((action) => action !== "selective-wipe" || selectiveWipeSupported(input))
    // Apple's `Settings` command is supervised-only. A User Enrollment is a
    // BYOD device we know is not supervised, so never advertise the rename.
    .filter(
      (action) => action !== "set-device-name" || isAppleSetDeviceNameDevice(input),
    )
    // Apple's LockScreenMessage exists only for supervised iPhone and iPadOS.
    // macOS, tvOS and visionOS have no such command.
    .filter(
      (action) => action !== "set-lock-screen-message" || isAppleLockScreenMessageDevice(input),
    )
    // Lost Mode is supervised iPhone/iPadOS only; the sound is only valid
    // while the device is actually in Lost Mode.
    .filter(
      (action) =>
        input.proto !== "apple" ||
        (action !== "start-lost-mode" && action !== "stop-lost-mode") ||
        isAppleLostModeDevice(input),
    )
    .filter(
      (action) =>
        input.proto !== "apple" ||
        action !== "play-lost-mode-sound" ||
        (isAppleLostModeDevice(input) && input.lostModeEnabled === true),
    )
    // `UserList` is a macOS command.
    .filter(
      (action) =>
        action !== "refresh-local-accounts" || (input.proto === "apple" && isMacOsDevice(input)),
    )
    // Apple rotation needs the managed account's GUID; Windows rotation is a
    // LAPS CSP action and only exists once a LAPS policy applies to the device.
    .filter(
      (action) =>
        action !== "rotate-local-admin-password" ||
        (input.proto === "apple" && isMacOsDevice(input) && Boolean(input.localAdminGuid)) ||
        (input.proto === "win" &&
          windowsLapsSupported(input) &&
          input.windowsLapsConfigured === true),
    )
    // CleanPC is Enterprise/Education only and destructive in both modes.
    .filter((action) => action !== "fresh-start" || windowsFreshStartSupported(input))
    // DiagnosticArchive exists on Windows 10 1903 and later.
    .filter((action) => action !== "collect-diagnostics" || windowsDiagnosticsSupported(input))
    // Rotation needs an encrypted, Entra- or hybrid-joined device.
    .filter(
      (action) => action !== "rotate-bitlocker-key" || windowsBitlockerRotationSupported(input),
    )
    .filter((action) => input.proto !== "android" || androidActionSupported(input, action));

  if (status !== "enrolled" && status !== "unenrolling") return [];

  const reported = capabilityTokens(input.capabilities);
  const narrowed = new Set<DeviceActionName>();

  for (const token of reported) {
    const action = ACTION_CAPABILITIES.get(token);

    if (action) narrowed.add(action);
  }

  const actions = narrowed.size > 0 ? base.filter((action) => narrowed.has(action)) : [...base];

  // Leaving management has its own endpoint and is never reported by a
  // device's command capabilities, so keep it when the platform supports it.
  if (
    status === "enrolled" &&
    ["apple", "win", "android"].includes(input.proto ?? "") &&
    !actions.includes("unenroll")
  )
    actions.push("unenroll");

  // A capability list describes the commands a device implements; it does not
  // list Mattrax's selective wipe lifecycle, so keep the BYOD action when the
  // device qualifies even if the list narrowed everything else.
  if (status === "enrolled" && selectiveWipeSupported(input) && !actions.includes("selective-wipe"))
    actions.push("selective-wipe");

  if (status === "unenrolling")
    return actions.filter((action) => action === "unenroll" || action === "sync");

  return actions;
};

export const deviceSupportsAction = (input: DeviceActionInput, action: DeviceActionName): boolean =>
  deviceAvailableActions(input).includes(action);

/**
 * Why an action is unavailable, in operator-facing wording. Callers use this
 * for the API error instead of leaking the internal capability model.
 */
export const deviceActionUnavailableReason = (
  input: DeviceActionInput,
  action: DeviceActionName,
): string => {
  if (action === "sync" && input.proto === "win")
    return "Windows devices have no push channel. Changes are applied on the next SyncML check-in; sync is not available.";

  if (input.status !== "enrolled")
    return "This action is only available while the device is enrolled.";

  if (
    input.proto === "android" &&
    (action === "wipe" || action === "selective-wipe") &&
    !input.ownership?.trim()
  )
    return "Android ownership has not been reported; collect inventory before choosing a wipe.";

  if (
    input.proto === "android" &&
    action === "reset-password" &&
    input.ownership?.trim().toUpperCase() === "PERSONALLY_OWNED"
  )
    return "Android only permits password resets on company-owned devices.";

  if (input.proto === "android" && action === "relinquish-ownership")
    return "Relinquishing ownership is only available on company-owned work profiles, not on fully managed or personally-owned devices.";

  if (action === "wipe" && !fullWipeSupported(input))
    return input.proto === "apple"
      ? "A full erase is not available on an Apple User Enrollment (BYOD) device: it would erase personal data. Use selective wipe instead."
      : "A full erase is not available on a personally-owned Android device. Use selective wipe to remove the work profile instead.";

  if (action === "selective-wipe" && input.proto === "win")
    return "Windows has no BYOD management channel. Selective wipe needs an Android work profile or an Apple User Enrollment device.";

  if (action === "selective-wipe" && input.proto === "apple")
    return "Selective wipe is only available on Apple User Enrollment (BYOD) devices. Supervised devices leave management with Unenroll or Erase.";

  if (
    action === "selective-wipe" &&
    input.proto === "android" &&
    input.managementMode?.trim().toUpperCase() === "DEVICE_OWNER"
  )
    return "Selective wipe deletes a work profile, but this Android device is Device Owner (fully managed or provisioned). Use a device wipe instead.";

  if (action === "selective-wipe")
    return "Selective wipe is only available on a personally-owned Android work profile.";

  if (action === "return-to-service" && input.proto === "apple" && input.enrollmentMode === "user")
    return "Return to Service erases the device and is not available on an Apple User Enrollment (BYOD) device. Use selective wipe to remove work data instead.";

  if (action === "fresh-start" && input.proto !== "win")
    return "Fresh Start is a Windows CleanPC action and is not available on this platform.";

  if (action === "fresh-start" && !windowsFreshStartEditionSupported(input.osEdition))
    return "Windows Fresh Start uses the CleanPC CSP, which is only available on Windows Enterprise and Education editions. This device reports " +
      (input.osEdition?.trim() || "an unknown edition") +
      ".";

  if (action === "fresh-start") {
    const build = windowsBuildNumber(input.osVersion, input.osBuild);

    if (build !== null && build < WINDOWS_FRESH_START_MIN_BUILD)
      return "Windows Fresh Start requires Windows 10 version 1703 (build 15063) or later.";
  }

  if (action === "collect-diagnostics" && input.proto !== "win")
    return "Diagnostic collection uses the Windows DiagnosticLog CSP and is not available on this platform.";

  if (action === "collect-diagnostics") {
    const build = windowsBuildNumber(input.osVersion, input.osBuild);

    if (build === null)
      return "This Windows device has not reported its OS build yet, so Mattrax cannot confirm that the DiagnosticLog CSP is available. Collect inventory first.";

    if (build < WINDOWS_DIAGNOSTICS_MIN_BUILD)
      return "Diagnostic collection requires Windows 10 version 1903 (build 18362) or later.";
  }

  if (action === "rotate-bitlocker-key" && input.proto !== "win")
    return "BitLocker key rotation is only available on Windows devices.";

  if (action === "rotate-bitlocker-key" && input.bitLockerEnabled !== true)
    return "BitLocker is not enabled on this device, so there is no recovery key to rotate.";

  if (action === "rotate-bitlocker-key" && !input.entraDeviceId?.trim())
    return "BitLocker recovery password rotation needs a Microsoft Entra device id: Entra joined or hybrid joined devices only. A plain AD-domain join has no Entra recovery-key store.";

  if (action === "rotate-bitlocker-key") {
    const build = windowsBuildNumber(input.osVersion, input.osBuild);

    if (build !== null && build < WINDOWS_BITLOCKER_ROTATION_MIN_BUILD)
      return "BitLocker recovery password rotation requires Windows 10 version 1909 (build 18363) or later.";
  }

  if (action === "rotate-local-admin-password" && input.proto === "win") {
    if (!windowsLapsSupported(input)) {
      const build = windowsBuildNumber(input.osVersion, input.osBuild);

      return build === null
        ? "This Windows device has not reported its OS build yet, so Mattrax cannot confirm Windows LAPS support. Collect inventory first."
        : "Windows LAPS requires Windows 11 22H2 (build " +
            WINDOWS_LAPS_MIN_BUILD +
            ") or later, or Windows Server 2025.";
    }

    if (input.windowsLapsConfigured !== true)
      return "No Windows LAPS policy applies to this device. Add a LAPS policy with a backup directory before rotating the local administrator password.";
  }

  if (action === "return-to-service" && input.proto === "apple")
    return "Return to Service requires iOS/iPadOS 17 or later, tvOS 18 or later, or visionOS 26 or later. Apple does not support it on macOS.";

  if (action === "schedule-os-update") {
    const major = majorOsVersion(input.osVersion);

    if (major !== null && major >= APPLE_SCHEDULE_OS_UPDATE_REMOVED_MAJOR)
      return `Apple removed the ScheduleOSUpdate command in ${isMacOsDevice(input) ? "macOS" : "iOS/iPadOS"} ${APPLE_SCHEDULE_OS_UPDATE_REMOVED_MAJOR}. Use the DDM software-update enforcement declaration instead.`;

    if (input.enrollmentMode === "user")
      return "ScheduleOSUpdate requires supervision. A user-enrolled (BYOD) device cannot run it.";

    if (/ios|ipados/i.test(input.osEdition ?? ""))
      return "iOS and iPadOS 17 or later use Apple's DDM declaration as the update path; ScheduleOSUpdate is only offered below 17 or on legacy delivery.";

    return "ScheduleOSUpdate is only available for supervised Apple devices.";
  }

  if (action === "set-device-name" && input.proto !== "apple")
    return "Applying a name to the device is only available for Apple devices. Windows and Android name delivery is not implemented yet.";

  if (action === "set-device-name" && input.enrollmentMode === "user")
    return "Apple User Enrollment (BYOD) devices cannot be renamed by the server. Only supervised devices accept the Settings command.";

  if (action === "set-device-name" && input.proto === "apple" && !isAppleSetDeviceNameDevice(input))
    return "Applying a name to the device is available on supervised iOS, iPadOS and macOS. watchOS, tvOS and visionOS have no verified rename command.";

  if (action === "set-lock-screen-message" && input.proto !== "apple")
    return "Lock screen messages are only available on supervised iPhone and iPad devices. macOS, tvOS, Windows and Android do not accept Apple's LockScreenMessage command.";

  if (action === "set-lock-screen-message" && input.enrollmentMode === "user")
    return "Apple User Enrollment (BYOD) devices are not supervised, so Apple does not accept a lock screen message on them.";

  if (
    action === "set-lock-screen-message" &&
    /mac/i.test(`${input.osEdition ?? ""} ${input.model ?? ""}`)
  )
    return "Apple's LockScreenMessage command is not available on macOS.";

  if (
    action === "set-lock-screen-message" &&
    /tvos|apple\s*tv/i.test(`${input.osEdition ?? ""} ${input.model ?? ""}`)
  )
    return "Apple's LockScreenMessage command is not available on tvOS.";

  if (
    action === "set-lock-screen-message" &&
    /visionos|apple\s*vision|watchos|audioos/i.test(`${input.osEdition ?? ""} ${input.model ?? ""}`)
  )
    return "Apple's LockScreenMessage command is only available on iPhone and iPad, not visionOS, watchOS or audioOS.";

  if ((action === "start-lost-mode" || action === "stop-lost-mode") && input.proto !== "apple")
    return "Lost Mode is only available on Apple devices.";

  if (
    (action === "start-lost-mode" ||
      action === "stop-lost-mode" ||
      action === "play-lost-mode-sound") &&
    input.enrollmentMode === "user"
  )
    return "Apple User Enrollment (BYOD) devices are not supervised, so Apple does not accept Lost Mode commands on them.";

  if (
    (action === "start-lost-mode" ||
      action === "stop-lost-mode" ||
      action === "play-lost-mode-sound") &&
    /mac/i.test(`${input.osEdition ?? ""} ${input.model ?? ""}`)
  )
    return "Apple's Lost Mode commands are not available on macOS.";

  if (
    (action === "start-lost-mode" ||
      action === "stop-lost-mode" ||
      action === "play-lost-mode-sound") &&
    /tvos|apple\s*tv/i.test(`${input.osEdition ?? ""} ${input.model ?? ""}`)
  )
    return "Apple's Lost Mode commands are not available on tvOS.";

  if (
    (action === "start-lost-mode" ||
      action === "stop-lost-mode" ||
      action === "play-lost-mode-sound") &&
    /visionos|apple\s*vision|watchos|audioos/i.test(`${input.osEdition ?? ""} ${input.model ?? ""}`)
  )
    return "Apple's Lost Mode commands are only available on iPhone and iPad, not visionOS, watchOS or audioOS.";

  if (action === "play-lost-mode-sound" && input.lostModeEnabled !== true)
    return "Play Lost Mode Sound is only available while the device is in Lost Mode.";

  if (action === "refresh-local-accounts" && (input.proto !== "apple" || !isMacOsDevice(input)))
    return "Local accounts are only reported by macOS. Apple does not inventory local accounts on iOS, iPadOS, tvOS or visionOS.";

  if (
    action === "rotate-local-admin-password" &&
    input.proto !== "win" &&
    (input.proto !== "apple" || !isMacOsDevice(input))
  )
    return "Only macOS devices and Windows devices managed by Windows LAPS have a managed local administrator password.";

  if (
    action === "rotate-local-admin-password" &&
    input.proto === "apple" &&
    !input.localAdminGuid
  )
    return "This Mac has not reported the GUID of its managed local administrator yet. Rotate after its next local-account inventory.";

  return `This device does not support the ${action} action.`;
};

/**
 * Apple's `Settings` command that writes the device's own name.
 *
 * The item is the documented shape:
 * `Settings: [{ Item: "DeviceName", DeviceName: "<name>" }]`. It is
 * supervised-only on macOS, iOS, iPadOS and tvOS.
 */
export const appleDeviceNameSettingsPayload = (name: string) => ({
  Settings: [{ Item: "DeviceName", DeviceName: name }],
});

/**
 * Read the `DeviceName` out of a queued `Settings` payload. Used when a
 * command result arrives so the applied name can be recorded without trusting
 * the device's next (possibly stale) inventory report.
 */
export const appleDeviceNameFromSettingsPayload = (
  payload: Schema.Json | null | undefined,
): string | undefined => {
  if (!Schema.is(Schema.JsonObject)(payload)) return undefined;

  const settings = payload["Settings"];

  if (!Array.isArray(settings)) return undefined;

  for (const item of settings) {
    if (!Schema.is(Schema.JsonObject)(item)) continue;

    if (item["Item"] !== "DeviceName") continue;

    const name = item["DeviceName"];

    if (Schema.is(Schema.String)(name)) return normalizeAppleDeviceName(name);
  }

  return undefined;
};

/**
 * Longest message Mattrax sends in Apple's LockScreenMessage command.
 *
 * Apple does not document a hard limit. 500 characters is long enough for a
 * return address and instructions while keeping the dashboard preview legible;
 * rejecting it here gives the administrator a useful error instead of a
 * truncated message on the device.
 */
export const APPLE_LOCK_SCREEN_MESSAGE_MAX_LENGTH = 500;

/** Policy configuration kind holding a group's default lock screen message. */
export const APPLE_LOCK_SCREEN_MESSAGE_CONFIGURATION_KIND = "mttx.apple.lockScreenMessage";

/**
 * Apple policy kinds delivered as DDM declarations (or their legacy profile
 * equivalent). A kind outside this list, such as the lock screen default, is
 * an imperative command and never has a declaration report.
 */
export const isDeclarableAppleConfigurationKind = (kind: string): boolean =>
  kind === "mttx.apple.device" ||
  kind === APP_PROTECTION_CONFIGURATION_KIND ||
  /^mttx\.apple\.(custom|certificate|declaration)\..+/.test(kind);

/** Normalise line endings, trim the message and reject an empty value. */
export const normalizeAppleLockScreenMessage = (
  value: string | null | undefined,
): string | undefined => {
  const message = value?.replaceAll(/\r\n?/g, "\n").trim();

  return message ? message : undefined;
};

/** A policy's lock screen message default. */
export type AppleLockScreenMessageConfiguration = {
  readonly message: string;
  readonly includeAssetTag: boolean;
};

/** Decode the policy configuration payload, tolerating older stored shapes. */
export const parseAppleLockScreenMessageConfiguration = (
  value: unknown,
): AppleLockScreenMessageConfiguration | undefined => {
  if (!Schema.is(Schema.JsonObject)(value)) return undefined;

  const message = value["message"];

  if (!Schema.is(Schema.String)(message)) return undefined;
  const normalized = normalizeAppleLockScreenMessage(message);

  if (!normalized) return undefined;
  const includeAssetTag = value["includeAssetTag"];

  return {
    message: normalized,
    includeAssetTag: Schema.is(Schema.Boolean)(includeAssetTag) ? includeAssetTag : false,
  };
};

/**
 * Why a lock screen message cannot be sent, in operator-facing wording.
 * Undefined means the request is valid.
 */
export const lockScreenMessageProblem = (input: {
  readonly message?: string | null;
  readonly includeAssetTag?: boolean | null;
  readonly assetTag?: string | null;
}): string | undefined => {
  const message = normalizeAppleLockScreenMessage(input.message);

  if (!message) return "Enter a lock screen message.";

  if (message.length > APPLE_LOCK_SCREEN_MESSAGE_MAX_LENGTH)
    return (
      "The lock screen message must be at most " +
      APPLE_LOCK_SCREEN_MESSAGE_MAX_LENGTH +
      " characters."
    );

  if (input.includeAssetTag === true && !input.assetTag?.trim())
    return "This device has no asset tag. Add one in Edit details, or turn off Include asset tag.";

  return undefined;
};

/** The message one device should show, after the per-device override wins. */
export type AppleLockScreenMessageResolution = {
  readonly message: string | undefined;
  readonly includeAssetTag: boolean;
  readonly source: "device" | "policy" | null;
  /** The policy supplying the default, when the source is policy. */
  readonly policyName?: string;
  /** Why the resolved configuration cannot be delivered, if it cannot. */
  readonly problem?: string;
};

/**
 * Resolve a device's lock screen message.
 *
 * A per-device message wins. A per-device includeAssetTag choice can override
 * the policy default on its own, so an operator can keep shared wording but
 * stop appending the asset tag (or the reverse).
 */
export const resolveAppleLockScreenMessage = (input: {
  readonly deviceMessage?: string | null;
  readonly deviceIncludeAssetTag?: boolean | null;
  readonly policy?: (AppleLockScreenMessageConfiguration & { readonly policyName?: string }) | null;
  readonly assetTag?: string | null;
}): AppleLockScreenMessageResolution => {
  const deviceMessage = normalizeAppleLockScreenMessage(input.deviceMessage);
  const policyMessage = normalizeAppleLockScreenMessage(input.policy?.message);
  const message = deviceMessage ?? policyMessage;
  const includeAssetTag = input.deviceIncludeAssetTag ?? input.policy?.includeAssetTag ?? false;
  const source = deviceMessage ? ("device" as const) : policyMessage ? ("policy" as const) : null;
  const problem = message
    ? lockScreenMessageProblem({ message, includeAssetTag, assetTag: input.assetTag })
    : undefined;

  return {
    message,
    includeAssetTag,
    source,
    ...(source === "policy" && input.policy?.policyName
      ? { policyName: input.policy.policyName }
      : {}),
    ...(problem ? { problem } : {}),
  };
};

/**
 * How long a failed profile install suppresses another automatic retry.
 * Mirrors the device-name push: an OS that rejects the profile must not receive
 * a fresh one on every check-in, while a genuine change is applied immediately.
 */
export const LOCK_SCREEN_MESSAGE_PUSH_RETRY_MS = 24 * 60 * 60 * 1000;
