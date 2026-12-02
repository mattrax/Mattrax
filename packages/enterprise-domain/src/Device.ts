import { ArchiveId, DeviceId, GroupId, PolicyId, UserId } from "@mattrax/crypto";
import { AppleUserActionName } from "./deviceActions.js";
import { DeviceActionName } from "./deviceActions.js";
import { DeviceAttributeValues } from "./attributes.js";
import { Schema } from "effect";
import { AutopilotDeviceInfo } from "./Autopilot.js";
import { GroupMembershipKind } from "./Group.js";
import { NullableString } from "./Errors.js";
import { WindowsActivationStatus } from "./deviceInventory.js";
import { CatalogueDeviceState } from "./catalogueState.js";
import { SoftwareUpdateSummaryResponse } from "./softwareUpdates.js";
import { WindowsFailurePhase } from "@mattrax/management-backend";
import { canTransition, isTerminalState } from "./stateMachine.js";
import type { TransitionTable } from "./stateMachine.js";

export { WindowsFailurePhase };

/**
 * Runtime value lists shared with the dashboard's URL decoding and option
 * lists. The schema and every derived type come from these arrays, so a new
 * protocol or status cannot be added to only one side of the API boundary.
 */
export const DEVICE_PROTOCOLS = ["apple", "win", "android"] as const;

export const DeviceProtocol = Schema.Literals(DEVICE_PROTOCOLS);

export const DEVICE_STATUSES = ["enrolling", "enrolled", "unenrolling", "unenrolled"] as const;

export const DeviceStatus = Schema.Literals(DEVICE_STATUSES);

export type DeviceStatus = typeof DeviceStatus.Type;

/**
 * Device enrolment lifecycle.
 *
 * `enrolling` covers both a first check-in and a device held in Setup
 * Assistant; it may repeat while Apple waits for `DeviceConfigured`. A managed
 * device becomes `unenrolling` when an operator removes management, and only
 * then does it become `unenrolled`. Unenrolment can also happen directly from
 * `enrolling` (an abandoned setup) or `enrolled` (a stale check-in window or a
 * remote wipe), so every non-terminal state may close. An unenrolled row is
 * kept for inventory and can enrol again.
 */
export const DEVICE_LIFECYCLE_TRANSITIONS = {
  enrolling: ["enrolling", "enrolled", "unenrolled"],
  enrolled: ["enrolled", "enrolling", "unenrolling", "unenrolled"],
  unenrolling: ["unenrolling", "enrolled", "unenrolled"],
  unenrolled: ["unenrolled", "enrolling"],
} as const satisfies TransitionTable<DeviceStatus>;

export const deviceCanTransition = (from: DeviceStatus, to: DeviceStatus): boolean =>
  canTransition(DEVICE_LIFECYCLE_TRANSITIONS, from, to);

export const DeviceFileVaultStatus = Schema.Literals(["enabled", "disabled", "unknown"]);

export type DeviceFileVaultStatus = typeof DeviceFileVaultStatus.Type;

/**
 * Escrowed secret kinds a device handover archive can contain. The order is
 * stable so the dashboard and audit metadata render it consistently.
 */
export const DEVICE_HANDOVER_SECRET_KINDS = [
  "filevault_recovery_key",
  "activation_lock_bypass_code",
  "recovery_lock_password",
  "local_admin_password",
  "bootstrap_token",
  /** A JSON array of escrowed BitLocker keys; the archive is passphrase-sealed. */
  "bitlocker_recovery_key",
] as const;

export const DeviceHandoverSecretKind = Schema.Literals(DEVICE_HANDOVER_SECRET_KINDS);

export type DeviceHandoverSecretKind = (typeof DEVICE_HANDOVER_SECRET_KINDS)[number];

/**
 * Android Management API state that does not apply to Apple or Windows.
 * Enum values are the raw AMAPI identifiers so a new Google value is surfaced
 * rather than dropped; the dashboard humanises them for display.
 */
export const AndroidDeviceInfo = Schema.Struct({
  /** `DEVICE_OWNER`, `PROFILE_OWNER` or `MANAGEMENT_MODE_UNSPECIFIED`. */
  managementMode: Schema.optional(NullableString),
  /** `COMPANY_OWNED`, `PERSONALLY_OWNED` or `OWNERSHIP_UNSPECIFIED`. */
  ownership: Schema.optional(NullableString),
  /** Raw AMAPI device state (`ACTIVE`, `DISABLED`, `PROVISIONING`, ...). */
  state: Schema.optional(NullableString),
  /** `softwareInfo.androidVersion`'s API level, for example `34`. */
  apiLevel: Schema.optional(Schema.NullOr(Schema.Number)),
  /** `softwareInfo.securityPatchLevel`, for example `2026-10-05`. */
  securityPatchLevel: Schema.optional(NullableString),
  appliedPolicyName: Schema.optional(NullableString),
  appliedPolicyVersion: Schema.optional(NullableString),
  enrollmentTokenName: Schema.optional(NullableString),
  /** Free-text reason Google shows on the device while it is disabled. */
  disabledReason: Schema.optional(NullableString),
  /** Registered network operator from `networkInfo`. */
  networkOperator: Schema.optional(NullableString),
  /** `memoryInfo.totalRam`, in bytes. */
  totalRam: Schema.optional(Schema.NullOr(Schema.Number)),
});

export type AndroidDeviceInfo = typeof AndroidDeviceInfo.Type;

/**
 * Windows activation and licence state reported by mattraxd.
 *
 * Windows does not expose activation through OMA-DM, so an agent samples
 * `SoftwareLicensingProduct` over WMI and posts the raw values. Windows
 * devices that have not run an agent, and every non-Windows device, have no
 * activation state at all (never a false "not activated").
 */
export const WindowsActivationInfo = Schema.Struct({
  /** Stable normalised state derived from `licenseStatus`. */
  status: WindowsActivationStatus,
  /** Raw `SoftwareLicensingProduct.LicenseStatus` (0-6). */
  licenseStatus: Schema.optional(Schema.NullOr(Schema.Number)),
  /** Raw licence product name, for example `Windows(R), Professional edition`. */
  licenseName: Schema.optional(NullableString),
  /** Raw `ProductKeyChannel`, for example `Retail` or `Volume:MAK`. */
  productKeyChannel: Schema.optional(NullableString),
  /** Edition reported by WMI, for example `Microsoft Windows 11 Pro`. */
  edition: Schema.optional(NullableString),
  /** When the agent last reported activation state. */
  updatedAt: Schema.optional(NullableString),
});

export type WindowsActivationInfo = typeof WindowsActivationInfo.Type;

/**
 * Windows security and join state collected by the inventory `Get` set.
 *
 * `null` means the device has not reported the node (or rejected it), which is
 * different from a reported `false`. Health rules only fire once the device
 * has reported a security snapshot (`updatedAt` is set).
 */
export const WindowsSecurityInfo = Schema.Struct({
  /** `DeviceStatus/Compliance/EncryptionCompliance`: 1 encrypted, 0 not. */
  bitLockerEnabled: Schema.optional(Schema.NullOr(Schema.Boolean)),
  /** Raw `BitLocker/Status/DeviceEncryptionStatus` bitmask (0 = compliant). */
  bitLockerStatus: Schema.optional(Schema.NullOr(Schema.Number)),
  /** Reported when a TPM is present; absent means no TPM answered the node. */
  tpmVersion: Schema.optional(NullableString),
  /** `DeviceStatus/SecureBootState`: 0 unsupported, 1 enabled, 2 disabled. */
  secureBootState: Schema.optional(Schema.NullOr(Schema.Number)),
  /** `DeviceStatus/DomainName`; empty when the device is not domain joined. */
  domainName: Schema.optional(NullableString),
  /** `DMClient/Provider/{ProviderID}/AADDeviceID`, when Entra joined. */
  entraDeviceId: Schema.optional(NullableString),
  /** Activation and licence state from the agent's WMI sample, if any. */
  activation: Schema.optional(WindowsActivationInfo),
  /** When the security snapshot was last written. */
  updatedAt: Schema.optional(NullableString),
});

export type WindowsSecurityInfo = typeof WindowsSecurityInfo.Type;

/** The last time an OMA-URI was rejected by the device. */
export const WindowsPolicyFailure = Schema.Struct({
  uri: Schema.String,
  /** SyncML status the device returned (for example `400` or `500`). */
  resultStatus: Schema.String,
  detail: Schema.String,
  at: Schema.String,
});

export type WindowsPolicyFailure = typeof WindowsPolicyFailure.Type;

/**
 * Per-device Windows policy delivery state.
 *
 * `appliedUris` are the nodes whose `Replace` the device acknowledged.
 * `pendingUris` are desired nodes delivered but not acknowledged yet.
 * `pendingRevertUris` are nodes removed from every policy whose `Delete` has
 * been delivered but not acknowledged. `revertedAt` records the last completed
 * revert, so a deployment view can distinguish "reverted" from "pending".
 */
export const WindowsPolicyInfo = Schema.Struct({
  appliedUris: Schema.Array(Schema.String),
  pendingUris: Schema.Array(Schema.String),
  pendingRevertUris: Schema.Array(Schema.String),
  failed: Schema.Array(WindowsPolicyFailure),
  updatedAt: Schema.optional(NullableString),
  revertedAt: Schema.optional(NullableString),
});

export type WindowsPolicyInfo = typeof WindowsPolicyInfo.Type;

/**
 * One failed Windows enrollment or management request.
 *
 * `deviceId` is absent when the failure happened before a device row existed
 * (a first enrollment that never completed); `deviceIdentifier` then carries
 * the Windows `DeviceID` the client asserted, if it got that far.
 */
export const WindowsMdmFailure = Schema.Struct({
  id: Schema.String,
  deviceId: Schema.optional(Schema.NullOr(DeviceId.schema)),
  deviceIdentifier: Schema.optional(NullableString),
  serial: Schema.optional(NullableString),
  hostname: Schema.optional(NullableString),
  phase: WindowsFailurePhase,
  /** Stable machine-readable cause, e.g. `certificate_signing_failed`. */
  code: Schema.String,
  message: Schema.String,
  /** Optional diagnostic text (internal error, OMA-URI). */
  detail: Schema.optional(NullableString),
  at: Schema.String,
});

export type WindowsMdmFailure = typeof WindowsMdmFailure.Type;

/** Tenant-level Windows failure rollup shown in Settings → Delivery. */
export const WindowsFailureQuery = Schema.Struct({
  /** Restrict to one device row; omitted means the whole tenant. */
  deviceId: Schema.optional(DeviceId.schema),
  limit: Schema.optional(Schema.Int.check(Schema.isBetween({ minimum: 1, maximum: 50 }))),
});

export type WindowsFailureQuery = typeof WindowsFailureQuery.Type;

export const WindowsFailureListResponse = Schema.Struct({
  /** Retained window in days; `0` means history is kept forever. */
  retentionDays: Schema.Number,
  /** Failures inside the retention window, using the same scope as `failures`. */
  count: Schema.Number,
  /** Newest first. */
  failures: Schema.Array(WindowsMdmFailure),
});

export type WindowsFailureListResponse = typeof WindowsFailureListResponse.Type;

export const WindowsDeviceInfo = Schema.Struct({
  security: WindowsSecurityInfo,
  policy: WindowsPolicyInfo,
});

export type WindowsDeviceInfo = typeof WindowsDeviceInfo.Type;

/** One `mdm.app` entry: an MDM-installed app and its install state. */
export const DeviceManagementApp = Schema.Struct({
  identifier: Schema.String,
  state: Schema.optional(NullableString),
  version: Schema.optional(NullableString),
  shortVersion: Schema.optional(NullableString),
});

export type DeviceManagementApp = typeof DeviceManagementApp.Type;

/**
 * The most recent `InstallProfile`/`RemoveProfile` command for a device's
 * lock screen profile. The command history is keyed by profile identifier in
 * its payload, so the detail endpoint resolves the matching row for the UI.
 */
export const DeviceLockScreenDelivery = Schema.Struct({
  id: Schema.String,
  requestType: Schema.String,
  status: Schema.String,
  statusLabel: Schema.String,
  resultStatus: Schema.optional(NullableString),
  resultDetail: Schema.optional(NullableString),
  createdAt: Schema.String,
  updatedAt: Schema.String,
  expiresAt: Schema.optional(NullableString),
});

export type DeviceLockScreenDelivery = typeof DeviceLockScreenDelivery.Type;

/** Where the device was when it last reported from Lost Mode. */
export const DeviceLostModeLocation = Schema.Struct({
  latitude: Schema.Number,
  longitude: Schema.Number,
  /** Radius of uncertainty in metres; absent when Apple did not report it. */
  horizontalAccuracy: Schema.optional(NullableString),
  verticalAccuracy: Schema.optional(NullableString),
  /** RFC 3339 instant Apple sampled the location. */
  reportedAt: Schema.optional(NullableString),
});

export type DeviceLostModeLocation = typeof DeviceLostModeLocation.Type;

/**
 * Apple Lost Mode state for one device.
 *
 * `location` is only present while Lost Mode is active: Apple's
 * `DeviceLocation` command has no meaning outside Lost Mode, and showing a
 * stale fix for a device that is no longer lost would be misleading.
 */
export const DeviceLostMode = Schema.Struct({
  enabled: Schema.Boolean,
  message: Schema.optional(NullableString),
  phone: Schema.optional(NullableString),
  footnote: Schema.optional(NullableString),
  requestedAt: Schema.optional(NullableString),
  acknowledgedAt: Schema.optional(NullableString),
  location: Schema.optional(Schema.NullOr(DeviceLostModeLocation)),
});

export type DeviceLostMode = typeof DeviceLostMode.Type;

/**
 * One local account from Apple's `UserList`.
 *
 * Metadata only. Apple does not report a password, home-directory contents or
 * keychain data, and it does not report whether an account is an administrator
 * or when it last logged in — those fields stay null instead of being guessed.
 */
export const DeviceLocalAccount = Schema.Struct({
  username: Schema.String,
  fullName: Schema.optional(NullableString),
  uid: Schema.optional(Schema.NullOr(Schema.Number)),
  guid: Schema.optional(NullableString),
  isAdmin: Schema.optional(Schema.NullOr(Schema.Boolean)),
  isManaged: Schema.Boolean,
  hasSecureToken: Schema.optional(Schema.NullOr(Schema.Boolean)),
  isLoggedIn: Schema.optional(Schema.NullOr(Schema.Boolean)),
  mobileAccount: Schema.optional(Schema.NullOr(Schema.Boolean)),
  lastLoginAt: Schema.optional(NullableString),
  lastSeenAt: Schema.String,
  reportedAt: Schema.String,
});

export type DeviceLocalAccount = typeof DeviceLocalAccount.Type;

/**
 * Apple-only state that is not part of the shared inventory row: Lost Mode and
 * the local-account inventory. Kept in one grouped field so the common device
 * payload (and the endpoint contract) stays small.
 */
export const DeviceAppleState = Schema.Struct({
  lostMode: Schema.optional(Schema.NullOr(DeviceLostMode)),
  localAccounts: Schema.optional(Schema.Array(DeviceLocalAccount)),
  localAccountsUpdatedAt: Schema.optional(NullableString),
  localAdminGuidKnown: Schema.optional(Schema.Boolean),
});

export type DeviceAppleState = typeof DeviceAppleState.Type;

/** One group a device belongs to, as shown on device list/detail rows. */
export const DeviceGroupRelation = Schema.Struct({
  id: GroupId.schema,
  name: Schema.String,
  /** `nested` means the device is inherited from a child group. */
  source: Schema.optional(GroupMembershipKind),
  /** Child groups that bring an inherited device in, when known. */
  inheritedFrom: Schema.optional(
    Schema.Array(Schema.Struct({ id: GroupId.schema, name: Schema.String })),
  ),
});

export type DeviceGroupRelation = typeof DeviceGroupRelation.Type;

/** A watch paired to an iPhone, or the iPhone a watch is paired to. */
export const DeviceWatchRelation = Schema.Struct({
  id: DeviceId.schema,
  name: Schema.String,
  serial: Schema.optional(NullableString),
  model: Schema.optional(NullableString),
  osVersion: Schema.optional(NullableString),
  status: DeviceStatus,
  lastSeenAt: Schema.String,
});

export type DeviceWatchRelation = typeof DeviceWatchRelation.Type;

export const DeviceRow = Schema.Struct({
  id: DeviceId.schema,
  proto: DeviceProtocol,
  name: Schema.String,
  model: Schema.optional(NullableString),
  modelIdentifier: Schema.optional(NullableString),
  serial: Schema.optional(NullableString),
  status: DeviceStatus,
  enrolledAt: Schema.String,
  lastSeenAt: Schema.String,
  /**
   * Check-in recency presence. Optional so stored snapshots and older clients
   * decode; the device endpoints always set it from `deriveDevicePresence`.
   */
  online: Schema.optional(Schema.Boolean),
  assetTag: Schema.optional(NullableString),
  notes: Schema.optional(NullableString),
  physicalName: Schema.optional(NullableString),
  /**
   * Whether "Apply name to device" is enabled. True makes the Apple check-in
   * re-queue a `Settings`/`DeviceName` command while the reported name still
   * differs. `null` means the administrator never chose; the dashboard
   * defaults it on for supervised Apple devices.
   */
  namePushEnabled: Schema.optional(Schema.NullOr(Schema.Boolean)),
  /** The last name the device acknowledged from a `Settings` command. */
  appliedName: Schema.optional(NullableString),
  appliedNameAt: Schema.optional(NullableString),
  /** True when the device-reported name differs from the management name. */
  nameDrift: Schema.optional(Schema.Boolean),
  /**
   * Per-device lock screen message override. Absent or null means the device
   * uses its policy's default, when one is assigned.
   */
  lockScreenMessage: Schema.optional(NullableString),
  /** Per-device choice to append the asset tag to the message. */
  lockScreenIncludeAssetTag: Schema.optional(Schema.NullOr(Schema.Boolean)),
  /** The effective message and where it came from, resolved for the detail page. */
  effectiveLockScreenMessage: Schema.optional(NullableString),
  effectiveLockScreenIncludeAssetTag: Schema.optional(Schema.NullOr(Schema.Boolean)),
  lockScreenMessageSource: Schema.optional(Schema.NullOr(Schema.Literals(["device", "policy"]))),
  /** The policy supplying the effective default, when the source is policy. */
  lockScreenPolicyName: Schema.optional(NullableString),
  /** Why the resolved message cannot be pushed (missing asset tag, ...). */
  lockScreenMessageProblem: Schema.optional(NullableString),
  /** The last message and asset tag the device acknowledged. */
  appliedLockScreenMessage: Schema.optional(NullableString),
  appliedLockScreenAssetTag: Schema.optional(NullableString),
  /** The management name when the message was last acknowledged. */
  appliedLockScreenName: Schema.optional(NullableString),
  appliedLockScreenAt: Schema.optional(NullableString),
  /**
   * Delivery state of the most recent lock screen profile command. Exposed as
   * unknown to keep the device response schema small; clients decode it with
   * `DeviceLockScreenDelivery`.
   */
  lockScreenDelivery: Schema.optional(Schema.Unknown),
  vendor: Schema.optional(NullableString),
  osEdition: Schema.optional(NullableString),
  osVersion: Schema.optional(NullableString),
  osBuild: Schema.optional(NullableString),
  diskTotal: Schema.optional(NullableString),
  diskUsed: Schema.optional(NullableString),
  /** FileVault state reported by the DDM inventory status items. */
  fileVaultEnabled: Schema.optional(Schema.NullOr(Schema.Boolean)),
  /** Normalised battery condition (for example `Good`, `Service Recommended`). */
  batteryHealth: Schema.optional(NullableString),
  /** Raw client capability list reported by `management.client-capabilities`. */
  capabilities: Schema.optional(Schema.NullOr(Schema.Unknown)),
  modelNumber: Schema.optional(NullableString),
  inventoryUpdatedAt: Schema.optional(NullableString),
  /** Normalised FileVault state shared by DDM inventory and SecurityInfo. */
  fileVaultStatus: Schema.optional(Schema.NullOr(DeviceFileVaultStatus)),
  /**
   * Normalised Windows activation state reported by mattraxd.
   * `null` for non-Windows devices and Windows devices that have not run it.
   */
  windowsActivationStatus: Schema.optional(Schema.NullOr(WindowsActivationStatus)),
  /** `passcode.is-present`; absent on macOS, which has no device passcode. */
  passcodePresent: Schema.optional(Schema.NullOr(Schema.Boolean)),
  /** `passcode.is-compliant`. */
  passcodeCompliant: Schema.optional(Schema.NullOr(Schema.Boolean)),
  /** `softwareupdate.install-state`. */
  osUpdateInstallState: Schema.optional(NullableString),
  osUpdatePendingVersion: Schema.optional(NullableString),
  osUpdatePendingBuild: Schema.optional(NullableString),
  osUpdateFailureReason: Schema.optional(NullableString),
  osUpdateFailureCount: Schema.optional(Schema.NullOr(Schema.Number)),
  osUpdateFailedAt: Schema.optional(NullableString),
  /** `security.lockdown-mode`. */
  securityLockdownMode: Schema.optional(Schema.NullOr(Schema.Boolean)),
  managedCertificateCount: Schema.optional(Schema.NullOr(Schema.Number)),
  /** Apps from the last `mdm.app` report (MDM-installed apps only). */
  managementApps: Schema.optional(Schema.NullOr(Schema.Array(DeviceManagementApp))),
  /**
   * Policy delivery path. `legacy` means the device cannot apply declarations
   * and receives `.mobileconfig` profiles instead.
   */
  declarationMode: Schema.optional(Schema.NullOr(Schema.Literals(["ddm", "legacy"]))),
  /** Why that path was chosen, for support. */
  declarationModeReason: Schema.optional(NullableString),
  declarationModeUpdatedAt: Schema.optional(NullableString),
  /** `SecurityInfo.ManagementStatus.IsActivationLockManageable`. */
  isActivationLockManageable: Schema.optional(Schema.NullOr(Schema.Boolean)),
  /**
   * ADE setup state. `awaitingConfiguration` is true while the device is held
   * in Setup Assistant; `configured` flips when the server's
   * `DeviceConfigured` command is acknowledged.
   */
  awaitingConfiguration: Schema.optional(Schema.NullOr(Schema.Boolean)),
  configured: Schema.optional(Schema.NullOr(Schema.Boolean)),
  setupReleasedAt: Schema.optional(NullableString),
  /** When an administrator requested Return to Service. */
  returnToServiceRequestedAt: Schema.optional(NullableString),
  /** When the device re-enrolled after Return to Service. */
  returnToServiceCompletedAt: Schema.optional(NullableString),
  /** Whether a device-generated Activation Lock bypass code is escrowed. */
  activationLockBypassCodeEscrowed: Schema.optional(Schema.Boolean),
  /** When the last `SecurityInfo` answer was persisted. */
  securityInfoUpdatedAt: Schema.optional(NullableString),
  /** True when that answer is older than the refresh window. */
  securityInfoStale: Schema.optional(Schema.Boolean),
  /**
   * Lost Mode and local-account state, present on Apple devices. Decode with
   * `DeviceAppleState`; other platforms omit it.
   */
  apple: Schema.optional(Schema.Unknown),
  /**
   * Device detail escrow metadata. The recovery key and bootstrap token are
   * never included in device payloads; use the recovery-key endpoint to read
   * the decrypted FileVault key.
   */
  recoveryKeyEscrowed: Schema.optional(Schema.Boolean),
  bootstrapTokenEscrowed: Schema.optional(Schema.Boolean),
  recoveryKeyUpdatedAt: Schema.optional(NullableString),
  recoveryKeyRotatedAt: Schema.optional(NullableString),
  /** `plaintext` or `cms` (CMS is unwrapped on reveal, never returned raw). */
  recoveryKeyFormat: Schema.optional(Schema.NullOr(Schema.Literals(["plaintext", "cms"]))),
  bootstrapTokenUpdatedAt: Schema.optional(NullableString),
  /**
   * The managed local administrator generated for macOS ADE setup. The
   * password is never included here; use the local-admin endpoint to reveal it.
   */
  localAdminUsername: Schema.optional(NullableString),
  localAdminPasswordEscrowed: Schema.optional(Schema.Boolean),
  localAdminUpdatedAt: Schema.optional(NullableString),
  applicationsUpdatedAt: Schema.optional(NullableString),
  /**
   * True when the installed-application inventory is older than the refresh
   * cadence (or has never been reported). The device page uses it to warn that
   * the software list may be out of date instead of presenting stale rows as
   * current.
   */
  applicationsStale: Schema.optional(Schema.Boolean),

  /** Android Management API state; absent for Apple and Windows devices. */
  android: Schema.optional(Schema.NullOr(AndroidDeviceInfo)),
  /** Windows security inventory and policy delivery state. */
  windows: Schema.optional(Schema.NullOr(WindowsDeviceInfo)),
  /**
   * Remote actions this device currently supports, derived from its platform,
   * enrollment status and reported capabilities. The dashboard renders its
   * action menu from this instead of guessing per platform.
   */
  /**
   * Kept as strings in the stored schema: expanding the action literal union
   * into every `DeviceRow` field pushes the endpoint group's declaration emit
   * past TypeScript's serialization limit. Decode with
   * `DeviceActionNameList` for the typed union.
   */
  actions: Schema.optional(Schema.Array(Schema.String)),
  /**
   * Apple Watches that completed pairing through this iPhone. Present on the
   * iPhone's detail payload; empty or absent for non-Apple devices.
   */
  pairedWatches: Schema.optional(Schema.Array(DeviceWatchRelation)),
  /** The iPhone a watch paired through. Present on a watch's detail payload. */
  pairedPhone: Schema.optional(Schema.NullOr(DeviceWatchRelation)),
  /** Windows Autopilot state when the device is also known to Autopilot. */
  autopilot: Schema.optional(Schema.NullOr(AutopilotDeviceInfo)),
  /**
   * Tenant-defined attribute values keyed by definition key. Present on device
   * detail and search rows; never includes attributes that have no value.
   */
  attributes: Schema.optional(DeviceAttributeValues),
  /** Group memberships, populated on device detail (not the list payload). */
  groups: Schema.optional(Schema.Array(DeviceGroupRelation)),
  /**
   * Derived health rollup. Present on search pages (one computation per page);
   * the `listDevices` payload omits it to avoid reading every declaration on a
   * whole-fleet listing.
   */
  health: Schema.optional(Schema.suspend(() => DeviceHealth)),
  /**
   * Derived macOS update status from the SOFA feed. Present on the device list,
   * search and detail payloads; other platforms report `unknown` with the
   * `platform_unsupported` code rather than a misleading "up to date".
   */
  osUpdate: Schema.optional(Schema.Json),
  /**
   * Tenant-policy compliance for this device. The device detail endpoint
   * populates it; list rows omit it and the fleet page derives the same value
   * from the OS version distribution.
   */
  osCompliance: Schema.optional(Schema.Json),
});

export type DeviceRow = typeof DeviceRow.Type;

/** One installed application reported by a managed device. */
export const DeviceApplication = Schema.Struct({
  /** Apple bundle id, Android package name or Windows product/registry key. */
  bundleId: Schema.String,
  name: Schema.optional(NullableString),
  version: Schema.optional(NullableString),
  shortVersion: Schema.optional(NullableString),
  /** Vendor as reported by Windows inventory (`Publisher`). */
  publisher: Schema.optional(NullableString),
  bundleSize: Schema.optional(Schema.NullOr(Schema.Number)),
  dynamicSize: Schema.optional(Schema.NullOr(Schema.Number)),
  hasUpdateAvailable: Schema.Boolean,
  isManaged: Schema.Boolean,
  lastReportedAt: Schema.String,
});

export type DeviceApplication = typeof DeviceApplication.Type;

export const DeviceApplicationsResponse = Schema.Struct({
  applications: Schema.Array(DeviceApplication),
  /** Catalogue titles assigned to or installed on this device. */
  catalogue: Schema.Array(CatalogueDeviceState),
});

export type DeviceApplicationsResponse = typeof DeviceApplicationsResponse.Type;

/** A tenant-wide software inventory row with its installed-device count. */
export const ApplicationInventoryRow = Schema.Struct({
  ...DeviceApplication.fields,
  /** Stable row key for tables: the bundle identifier. */
  id: Schema.String,
  deviceCount: Schema.Number,
});

export type ApplicationInventoryRow = typeof ApplicationInventoryRow.Type;

export const ApplicationInventoryQuery = Schema.Struct({
  /** Matches bundle identifier and display name. */
  q: Schema.optional(Schema.String),
  managed: Schema.optional(Schema.Literals(["managed", "unmanaged"])),
  updates: Schema.optional(Schema.Literals(["available"])),
  limit: Schema.optional(Schema.Number),
  offset: Schema.optional(Schema.Number),
});

export type ApplicationInventoryQuery = typeof ApplicationInventoryQuery.Type;

export const ApplicationInventoryResponse = Schema.Struct({
  applications: Schema.Array(ApplicationInventoryRow),
  /** Total matching bundle identifiers before pagination. */
  total: Schema.Number,
});

export type ApplicationInventoryResponse = typeof ApplicationInventoryResponse.Type;

/**
 * One installed software result for the command palette.
 *
 * The inventory has a row per device, so search aggregates by bundle id,
 * version and publisher: the palette shows one result per app/version with the
 * number of devices that reported it.
 */
export const SoftwareSearchRow = Schema.Struct({
  /** Display name reported by the device, falling back to the bundle id. */
  name: Schema.String,
  /** Apple bundle id, Android package name or Windows product key. */
  bundleId: Schema.String,
  version: Schema.optional(NullableString),
  /** Apple `shortVersion`; matched by search but not shown in the hint. */
  shortVersion: Schema.optional(NullableString),
  /** Vendor (`Publisher` on Windows, otherwise an app-store vendor). */
  publisher: Schema.optional(NullableString),
  /** Distinct devices reporting this app/version/publisher. */
  deviceCount: Schema.Number,
});

export type SoftwareSearchRow = typeof SoftwareSearchRow.Type;

/** Decrypted FileVault recovery key. Never returned by list/detail endpoints. */
export const DeviceRecoveryKeyResponse = Schema.Struct({
  recoveryKey: Schema.String,
  /** When the escrowed value was last received from the device. */
  updatedAt: Schema.String,
  /** When the value last changed. */
  rotatedAt: Schema.optional(NullableString),
});

export type DeviceRecoveryKeyResponse = typeof DeviceRecoveryKeyResponse.Type;

/** The managed local administrator account created during macOS ADE setup. */
export const DeviceLocalAdminResponse = Schema.Struct({
  username: Schema.String,
  password: Schema.String,
  /** When the account password was last generated. */
  updatedAt: Schema.String,
});

export type DeviceLocalAdminResponse = typeof DeviceLocalAdminResponse.Type;

/**
 * Device-generated Activation Lock bypass code. Apple only returns a code
 * before Activation Lock is enabled, so an empty escrow is not proof that the
 * device is clear.
 */
export const DeviceActivationLockBypassCodeResponse = Schema.Struct({
  bypassCode: Schema.String,
  /** When the escrowed code was last received from the device. */
  updatedAt: Schema.String,
  /** When the code last changed. */
  rotatedAt: Schema.optional(NullableString),
  /** `ManagementStatus.IsActivationLockManageable` from the last report. */
  isActivationLockManageable: Schema.optional(Schema.NullOr(Schema.Boolean)),
});

export type DeviceActivationLockBypassCodeResponse =
  typeof DeviceActivationLockBypassCodeResponse.Type;

/**
 * Export escrowed secrets for one device or a batch before deleting the rows.
 * The passphrase seals the archive in the browser-facing API and is never
 * persisted; the reason is mandatory so the audit trail explains the export.
 */
export const DeviceHandoverRequest = Schema.Struct({
  ids: Schema.Array(Schema.String),
  /** Operator-supplied passphrase for the sealed archive. Never stored. */
  passphrase: Schema.String,
  /** Why the devices are leaving management, recorded in the audit log. */
  reason: Schema.String,
});

export type DeviceHandoverRequest = typeof DeviceHandoverRequest.Type;

/** One archive that was written to object storage, without its contents. */
export const DeviceHandoverArchiveInfo = Schema.Struct({
  id: ArchiveId.schema,
  filename: Schema.String,
  /** Unix ISO timestamp; the signed download stops working after this. */
  expiresAt: Schema.String,
  deviceCount: Schema.Number,
  /** Every secret kind across the archive; per-device kinds are inside it. */
  secretKinds: Schema.Array(DeviceHandoverSecretKind),
  /** Single-use token for the download endpoint. */
  downloadToken: Schema.String,
});

export type DeviceHandoverArchiveInfo = typeof DeviceHandoverArchiveInfo.Type;

/** Presence-only impact of deleting devices, used to warn before delete. */
export const DeviceHandoverImpactRequest = Schema.Struct({
  ids: Schema.Array(DeviceId.schema),
});

export type DeviceHandoverImpactRequest = typeof DeviceHandoverImpactRequest.Type;

export const DeviceHandoverImpactEntry = Schema.Struct({
  id: DeviceId.schema,
  name: Schema.String,
  secretKinds: Schema.Array(DeviceHandoverSecretKind),
});

export type DeviceHandoverImpactEntry = typeof DeviceHandoverImpactEntry.Type;

export const DeviceHandoverImpactResponse = Schema.Struct({
  devices: Schema.Array(DeviceHandoverImpactEntry),
  /** Whether the caller holds `devices.handover` and can export or delete. */
  canExport: Schema.Boolean,
});

export type DeviceHandoverImpactResponse = typeof DeviceHandoverImpactResponse.Type;

/** Tenant FileVault personal recovery key escrow identity (public half only). */
export const AppleFdeEscrowKeyInfo = Schema.Struct({
  configured: Schema.Boolean,
  /** PEM certificate; the private key never leaves the backend. */
  certificatePem: Schema.optional(NullableString),
  fingerprintSha256: Schema.optional(NullableString),
  subject: Schema.optional(NullableString),
  notAfter: Schema.optional(NullableString),
  source: Schema.optional(Schema.NullOr(Schema.Literals(["generated", "uploaded"]))),
  createdAt: Schema.optional(NullableString),
  updatedAt: Schema.optional(NullableString),
});

export type AppleFdeEscrowKeyInfo = typeof AppleFdeEscrowKeyInfo.Type;

/** Upload a matching certificate/private-key pair for FileVault escrow. */
export const UploadAppleFdeEscrowKeyRequest = Schema.Struct({
  certificatePem: Schema.String,
  /** Unencrypted PKCS#8 PEM private key. */
  privateKeyPem: Schema.String,
});

export type UploadAppleFdeEscrowKeyRequest = typeof UploadAppleFdeEscrowKeyRequest.Type;

/**
 * Lifecycle of a queued MDM command.
 *
 * `queued`, `sent`, `deferred` and `accepted` are active. `accepted` means the
 * device acknowledged an asynchronous command (for example BitLocker key
 * rotation) and is still processing it; it must never be re-delivered.
 * `succeeded` and `failed` are outcomes reported by the device (or reconciled
 * from what it reports). `expired` means the delivery deadline
 * passed before the device ran it, `superseded` means a newer command made it
 * obsolete, and `cancelled` means the device left management first.
 */
export const DeviceCommandStatus = Schema.Literals([
  "queued",
  "sent",
  "accepted",
  "deferred",
  "succeeded",
  "failed",
  "expired",
  "superseded",
  "cancelled",
  "unknown",
]);

export type DeviceCommandStatus = typeof DeviceCommandStatus.Type;

/** Statuses where the device can still run the command. */
export const DEVICE_COMMAND_ACTIVE_STATUSES = ["queued", "sent", "accepted", "deferred"] as const;

/** Result status recorded when the server, not the device, resolved a command. */
export const DEVICE_COMMAND_RECONCILED_RESULT_STATUS = "Reconciled";

export const DEVICE_COMMAND_STATUS_LABELS: Record<DeviceCommandStatus, string> = {
  queued: "Queued",
  sent: "Sent",
  accepted: "Accepted by device",
  deferred: "Deferred by device",
  succeeded: "Succeeded",
  failed: "Failed",
  expired: "Expired",
  superseded: "Superseded",
  cancelled: "Cancelled",
  unknown: "Unknown",
};

/**
 * Map a stored status onto the public lifecycle. Rows written before the
 * lifecycle was introduced stored Apple's `NotNow` result as `not-now`.
 */
export const normalizeDeviceCommandStatus = (
  value: string | null | undefined,
): DeviceCommandStatus => {
  switch (value) {
    case "queued":
    case "sent":
    case "accepted":
    case "succeeded":
    case "failed":
    case "expired":
    case "superseded":
    case "cancelled":
      return value;
    case "deferred":
    case "not-now":
      return "deferred";
    default:
      return "unknown";
  }
};

/**
 * Allowed command moves.
 *
 * Delivery is a retry loop: a `sent` command may be re-queued after a missed
 * acknowledge, and iOS reports `Idle` or `NotNow` after delivery, so the active
 * states can move back and forth. Only the outcomes are terminal. `unknown` is
 * the read-only result of normalising a legacy row; it is never written.
 */
export const DEVICE_COMMAND_TRANSITIONS = {
  queued: [
    "queued",
    "sent",
    "accepted",
    "deferred",
    "succeeded",
    "failed",
    "expired",
    "superseded",
    "cancelled",
  ],
  sent: [
    "sent",
    "queued",
    "accepted",
    "deferred",
    "succeeded",
    "failed",
    "expired",
    "superseded",
    "cancelled",
  ],
  accepted: ["accepted", "succeeded", "failed", "expired", "superseded", "cancelled"],
  deferred: [
    "deferred",
    "queued",
    "sent",
    "accepted",
    "succeeded",
    "failed",
    "expired",
    "superseded",
    "cancelled",
  ],
  succeeded: [],
  failed: [],
  expired: [],
  superseded: [],
  cancelled: [],
  unknown: [],
} as const satisfies TransitionTable<DeviceCommandStatus>;

export const deviceCommandCanTransition = (
  from: DeviceCommandStatus,
  to: DeviceCommandStatus,
): boolean => canTransition(DEVICE_COMMAND_TRANSITIONS, from, to);

export const deviceCommandIsTerminal = (status: DeviceCommandStatus): boolean =>
  isTerminalState(DEVICE_COMMAND_TRANSITIONS, status);

/** Whether the device can still run the command. */
export const deviceCommandIsActive = (value: string | null | undefined): boolean => {
  const status = normalizeDeviceCommandStatus(value);

  return (DEVICE_COMMAND_ACTIVE_STATUSES as readonly DeviceCommandStatus[]).includes(status);
};

/** Short, human-readable label for a stored command status. */
export const deviceCommandStatusLabel = (value: string | null | undefined): string =>
  DEVICE_COMMAND_STATUS_LABELS[normalizeDeviceCommandStatus(value)];

export const DeviceCommandInfo = Schema.Struct({
  id: Schema.String,
  requestType: Schema.String,
  status: DeviceCommandStatus,
  /** Human-readable lifecycle label for the status. */
  statusLabel: Schema.String,
  /** OMA-URI (Windows) or target the command addressed, when it carries one. */
  locURI: Schema.optional(NullableString),
  resultStatus: Schema.optional(NullableString),
  resultDetail: Schema.optional(NullableString),
  createdAt: Schema.String,
  updatedAt: Schema.String,
  /** Delivery deadline. Absent only for request types without a budget. */
  expiresAt: Schema.optional(NullableString),
});

export const DeviceCommandsResponse = Schema.Struct({
  commands: Schema.Array(DeviceCommandInfo),
});

export const DeviceDeclarationInfo = Schema.Struct({
  identifier: Schema.String,
  declarationType: Schema.String,
  active: Schema.Boolean,
  valid: Schema.String,
  serverToken: Schema.optional(NullableString),
  reasons: Schema.optional(Schema.NullOr(Schema.Unknown)),
  updatedAt: Schema.String,
});

export const DeviceDeclarationsResponse = Schema.Struct({
  declarations: Schema.Array(DeviceDeclarationInfo),
});

/**
 * Derived health rollup. `missing` is the MIA state: the device is still
 * enrolled but has not checked in for the MIA threshold (14 days), which sits
 * between `attention` (stale at 7 days) and the 30-day auto-unenrol.
 */
export const DEVICE_HEALTH_LEVELS = [
  "healthy",
  "attention",
  "missing",
  "critical",
  "unknown",
] as const;

export const DeviceHealthLevel = Schema.Literals(DEVICE_HEALTH_LEVELS);

export type DeviceHealthLevel = typeof DeviceHealthLevel.Type;

export const DeviceHealthReasonSeverity = Schema.Literals(["info", "warning", "critical"]);

export type DeviceHealthReasonSeverity = typeof DeviceHealthReasonSeverity.Type;

export const DeviceHealthReason = Schema.Struct({
  code: Schema.String,
  label: Schema.String,
  severity: DeviceHealthReasonSeverity,
});

export type DeviceHealthReason = typeof DeviceHealthReason.Type;

export const DeviceHealth = Schema.Struct({
  level: DeviceHealthLevel,
  reasons: Schema.Array(DeviceHealthReason),
  lastSeenAt: Schema.optional(NullableString),
  stale: Schema.Boolean,
  /** Check-in recency presence; absent on rows derived before it existed. */
  online: Schema.optional(Schema.Boolean),
});

export type DeviceHealth = typeof DeviceHealth.Type;

/** Identity certificate metadata. Private keys are never exposed. */
export const DeviceCertificateInfo = Schema.Struct({
  serial: Schema.String,
  notAfter: Schema.String,
  revokedAt: Schema.optional(NullableString),
  createdAt: Schema.String,
});

export type DeviceCertificateInfo = typeof DeviceCertificateInfo.Type;

/**
 * A certificate visible on a device, from Apple's managed-certificate status
 * item or from the policy material Mattrax delivers.
 *
 * `apple-inventory` entries are device evidence. `policy-material` entries
 * are the certificate a policy is configured to install (with its expiry), and
 * on Windows they are the only certificate inventory Mattrax has. `scep`
 * entries are Mattrax-issued identity certificates.
 */
export const DeviceManagedCertificateInfo = Schema.Struct({
  identifier: Schema.String,
  subject: Schema.String,
  isIdentity: Schema.Boolean,
  fingerprintSha256: Schema.optional(NullableString),
  notAfter: Schema.optional(NullableString),
  source: Schema.Literals(["apple-inventory", "policy-material", "scep"]),
  policyId: Schema.optional(Schema.NullOr(PolicyId.schema)),
  kind: Schema.optional(NullableString),
});

export type DeviceManagedCertificateInfo = typeof DeviceManagedCertificateInfo.Type;

/** Error codes Apple reports when a push cannot be delivered. */
export const DevicePushErrorCode = Schema.Literals(["invalid_token", "delivery_failed"]);

export type DevicePushErrorCode = typeof DevicePushErrorCode.Type;

export const DevicePushInfo = Schema.Struct({
  /** The device has a token and push magic, so a push could be attempted. */
  configured: Schema.Boolean,
  lastAttemptAt: Schema.optional(NullableString),
  lastSuccessAt: Schema.optional(NullableString),
  lastError: Schema.optional(NullableString),
  lastErrorCode: Schema.optional(Schema.NullOr(DevicePushErrorCode)),
  consecutiveFailures: Schema.Number,
  /** Apple rejected the token; the device has to enroll again. */
  invalidToken: Schema.Boolean,
});

export type DevicePushInfo = typeof DevicePushInfo.Type;

/**
 * One user connection Apple reports for a device.
 *
 * `platformUserId` is Apple's opaque identifier (`UserID`/`EnrollmentUserID`).
 * A user channel is only usable once `UserAuthenticate` approved it (or the
 * enrollment is an Apple User Enrollment); `configured` says whether APNs push
 * credentials exist for it.
 */
export const AppleDeviceUserProfile = Schema.Struct({
  identifier: Schema.String,
  displayName: Schema.optional(NullableString),
  payloadType: Schema.optional(NullableString),
  managed: Schema.Boolean,
});

export type AppleDeviceUserProfile = typeof AppleDeviceUserProfile.Type;

/** How an Apple user channel was bound to a directory person. */
export const AppleUserIdentitySource = Schema.Literals([
  "certificate",
  "managed-apple-account",
  "byod-sign-in",
  "manual",
]);

export type AppleUserIdentitySource = typeof AppleUserIdentitySource.Type;

export const AppleUserDirectoryIdentity = Schema.Struct({
  userId: UserId.schema,
  name: Schema.String,
  email: Schema.String,
  source: AppleUserIdentitySource,
  /** The IdP subject the binding was verified against, when there is one. */
  upn: Schema.optional(NullableString),
  verifiedAt: Schema.optional(NullableString),
});

export type AppleUserDirectoryIdentity = typeof AppleUserDirectoryIdentity.Type;

export const BindAppleUserIdentityRequest = Schema.Struct({
  /** Directory user this channel belongs to. */
  userId: UserId.schema,
});

export type BindAppleUserIdentityRequest = typeof BindAppleUserIdentityRequest.Type;

export const AppleDeviceUser = Schema.Struct({
  platformUserId: Schema.String,
  shortName: Schema.optional(NullableString),
  longName: Schema.optional(NullableString),
  /**
   * `authenticated` means UserAuthenticate bound the user to the device.
   * `enrollment` means the user came from an Apple User Enrollment, where the
   * enrollment itself is the user. `unbound` is a row that has a push channel
   * (Shared iPad) but no handshake.
   */
  binding: Schema.Literals(["authenticated", "enrollment", "unbound"]),
  /** A push token and push magic are stored for this channel. */
  configured: Schema.Boolean,
  authenticatedAt: Schema.optional(NullableString),
  lastSeenAt: Schema.optional(NullableString),
  push: DevicePushInfo,
  /** Profiles the user channel last reported for its login context. */
  profiles: Schema.Array(AppleDeviceUserProfile),
  /**
   * The directory person this channel is bound to. User-scoped policy is only
   * delivered for a bound channel.
   */
  identity: Schema.optional(Schema.NullOr(AppleUserDirectoryIdentity)),
  /** Per-user actions currently available on this channel. */
  actions: Schema.Array(Schema.String),
});

export type AppleDeviceUser = typeof AppleDeviceUser.Type;

export const AppleDeviceUsersResponse = Schema.Struct({
  users: Schema.Array(AppleDeviceUser),
  /** How the device itself is enrolled (BYOD devices have one user). */
  enrollmentMode: Schema.optional(Schema.NullOr(Schema.Literals(["device", "user"]))),
});

export type AppleDeviceUsersResponse = typeof AppleDeviceUsersResponse.Type;

/** Tenant-wide APNs delivery rollup. */
export const DevicePushHealthCounts = Schema.Struct({
  /** Apple devices that currently have a push token and magic. */
  configured: Schema.Number,
  /** Devices with at least one recorded delivery attempt. */
  attempted: Schema.Number,
  /** Last delivery succeeded and no failure is outstanding. */
  succeeded: Schema.Number,
  /** Devices whose most recent delivery has not been followed by a success. */
  failing: Schema.Number,
  /** Devices Apple has told us can no longer receive pushes. */
  invalidToken: Schema.Number,
});

export type DevicePushHealthCounts = typeof DevicePushHealthCounts.Type;

export const DevicePushFailure = Schema.Struct({
  deviceId: DeviceId.schema,
  deviceName: Schema.String,
  at: Schema.String,
  error: Schema.optional(NullableString),
  errorCode: Schema.optional(Schema.NullOr(DevicePushErrorCode)),
  consecutiveFailures: Schema.Number,
});

export type DevicePushFailure = typeof DevicePushFailure.Type;

export const DevicePushHealthResponse = Schema.Struct({
  counts: DevicePushHealthCounts,
  recentFailures: Schema.Array(DevicePushFailure),
});

export type DevicePushHealthResponse = typeof DevicePushHealthResponse.Type;

/** Chronological per-device feed assembled from existing records. */
export const DeviceActivityKind = Schema.Literals([
  "audit",
  "command",
  "declaration",
  "lifecycle",
  "certificate",
]);

export type DeviceActivityKind = typeof DeviceActivityKind.Type;

export const DeviceActivityEntry = Schema.Struct({
  id: Schema.String,
  kind: DeviceActivityKind,
  title: Schema.String,
  detail: Schema.optional(NullableString),
  status: Schema.optional(NullableString),
  at: Schema.String,
});

export type DeviceActivityEntry = typeof DeviceActivityEntry.Type;

export const DeviceActivityResponse = Schema.Struct({
  events: Schema.Array(DeviceActivityEntry),
  /** Older events exist behind this page; request the next page with `nextCursor`. */
  hasMore: Schema.Boolean,
  /**
   * Opaque keyset position of the last event on this page. Absent when there
   * is no older activity. Clients must not parse or construct it.
   */
  nextCursor: Schema.optional(NullableString),
});

export type DeviceActivityResponse = typeof DeviceActivityResponse.Type;

export const DeviceHealthResponse = Schema.Struct({
  health: DeviceHealth,
  declarations: Schema.Array(DeviceDeclarationInfo),
  /** Mattrax-issued SCEP identities. */
  certificates: Schema.Array(DeviceCertificateInfo),
  /**
   * Certificate evidence and policy material for the device page. Apple DDM
   * reports managed certificates; Windows has no certificate inventory, so its
   * entries describe what a policy delivers and are labelled as such.
   */
  managedCertificates: Schema.Array(DeviceManagedCertificateInfo),
  push: DevicePushInfo,
  /** Windows security inventory, absent for other platforms. */
  windows: Schema.optional(Schema.NullOr(WindowsSecurityInfo)),
});

export type DeviceHealthResponse = typeof DeviceHealthResponse.Type;

export const DeviceHealthCounts = Schema.Struct({
  total: Schema.Number,
  healthy: Schema.Number,
  attention: Schema.Number,
  critical: Schema.Number,
  /** Enrolled devices past the MIA threshold (14 days without a check-in). */
  missing: Schema.Number,
  /**
   * Devices past the stale threshold (7 days), regardless of their health
   * level. MIA devices are stale too, so this count includes `missing`.
   */
  stale: Schema.Number,
  unknown: Schema.Number,
});

export type DeviceHealthCounts = typeof DeviceHealthCounts.Type;

export const DeviceHealthReasonGroup = Schema.Struct({
  /** Stable rule code, for grouping across devices. */
  code: Schema.String,
  /** High-level wording suitable for an overview. */
  label: Schema.String,
  severity: DeviceHealthReasonSeverity,
  /** Devices carrying this reason. */
  count: Schema.Number,
});

export type DeviceHealthReasonGroup = typeof DeviceHealthReasonGroup.Type;

/** A non-healthy device resolved to the fields the overview renders. */
export const DeviceHealthAttentionDevice = Schema.Struct({
  id: DeviceId.schema,
  name: Schema.String,
  level: DeviceHealthLevel,
  reasons: Schema.Array(DeviceHealthReason),
  lastSeenAt: NullableString,
});

export type DeviceHealthAttentionDevice = typeof DeviceHealthAttentionDevice.Type;

export const DeviceHealthSummaryResponse = Schema.Struct({
  counts: DeviceHealthCounts,
  /** Fleet-level signals, critical first. Empty when every device is healthy. */
  reasons: Schema.Array(DeviceHealthReasonGroup),
  /** Worst devices to surface; the full list lives on the devices page. */
  devices: Schema.Array(DeviceHealthAttentionDevice),
  /**
   * Software-update rollup derived from the same fleet snapshot. The overview
   * banners read both summaries from this one response.
   */
  software: SoftwareUpdateSummaryResponse,
});

export type DeviceHealthSummaryResponse = typeof DeviceHealthSummaryResponse.Type;

/**
 * Tenant credential rollup. `missing` means the credential has not been
 * configured; `unknown` means it exists but its expiry could not be parsed.
 */
export const CredentialLevel = Schema.Literals([
  "ok",
  "warning",
  "critical",
  "expired",
  "missing",
  "unknown",
]);

export type CredentialLevel = typeof CredentialLevel.Type;

export const CredentialInfo = Schema.Struct({
  configured: Schema.Boolean,
  expiresAt: Schema.optional(NullableString),
  /** Whole days until expiry; zero or negative once expired. Null when unparseable. */
  daysLeft: Schema.optional(Schema.NullOr(Schema.Number)),
  level: CredentialLevel,
});

export type CredentialInfo = typeof CredentialInfo.Type;

export const DeviceCertificateCounts = Schema.Struct({
  total: Schema.Number,
  /** Active certificates expiring within 30 days. */
  expiringSoon: Schema.Number,
  expired: Schema.Number,
  revoked: Schema.Number,
});

export type DeviceCertificateCounts = typeof DeviceCertificateCounts.Type;

/**
 * APNs credential health. `keyMatchesCertificate` is null when no private key
 * is stored (a certificate uploaded without the paired CSR key) or the key
 * cannot be read; `topicMatchesCertificate` is null when the certificate is
 * unparseable. A mismatch is a hard failure — pushes cannot be delivered.
 */
export const ApnsCredentialHealth = Schema.Struct({
  ...CredentialInfo.fields,
  commonName: NullableString,
  topic: NullableString,
  keyConfigured: Schema.Boolean,
  keyMatchesCertificate: Schema.NullOr(Schema.Boolean),
  topicMatchesCertificate: Schema.NullOr(Schema.Boolean),
  /** Apple Push Certificates Portal: renew here with the same Apple Account. */
  renewalUrl: Schema.String,
});

export type ApnsCredentialHealth = typeof ApnsCredentialHealth.Type;

/** A retired SCEP CA that is still a verification anchor during the overlap. */
export const ScepRetiredCaState = Schema.Struct({
  fingerprintSha256: Schema.String,
  source: Schema.Literals(["generated", "imported"]),
  retiredAt: Schema.String,
  /** Last moment identities issued by this CA are accepted. */
  trustUntil: Schema.String,
  notAfter: Schema.String,
  daysUntilUntrusted: Schema.Number,
  /** Active identities still chained to this CA. */
  identities: Schema.Number,
});

export type ScepRetiredCaState = typeof ScepRetiredCaState.Type;

/**
 * SCEP CA health, including the rotation state. `rotationDue` is the point at
 * which maintenance rotates automatically; `retiring` lists predecessor CAs
 * that still verify identities issued before that rotation.
 */
export const ScepCaCredentialHealth = Schema.Struct({
  ...CredentialInfo.fields,
  commonName: NullableString,
  fingerprintSha256: NullableString,
  source: Schema.NullOr(Schema.Literals(["generated", "imported"])),
  rotationDue: Schema.Boolean,
  /** When automatic rotation starts; null when no CA exists yet. */
  rotationDueAt: NullableString,
  retiring: Schema.Array(ScepRetiredCaState),
  /** Active identities with no recorded issuing CA (issued before rotation history). */
  unattributedIdentities: Schema.Number,
  /** Active identities whose issuing CA is no longer trusted. */
  untrustedIdentities: Schema.Number,
});

export type ScepCaCredentialHealth = typeof ScepCaCredentialHealth.Type;

/**
 * Deployment origin TLS certificate. It is shared by every tenant because they
 * share the enrolment origin; the row is the latest scheduled probe.
 */
export const ServerCertificateInfo = Schema.Struct({
  ...CredentialInfo.fields,
  origin: NullableString,
  hostname: NullableString,
  checkedAt: NullableString,
  subject: NullableString,
  issuer: NullableString,
  authorized: Schema.NullOr(Schema.Boolean),
  authorizationError: NullableString,
  /** Why the last probe failed; null when it completed. */
  error: NullableString,
});

export type ServerCertificateInfo = typeof ServerCertificateInfo.Type;

export const CredentialHealthResponse = Schema.Struct({
  apns: ApnsCredentialHealth,
  scepCa: ScepCaCredentialHealth,
  deviceCertificates: DeviceCertificateCounts,
  serverCertificate: ServerCertificateInfo,
});

export type CredentialHealthResponse = typeof CredentialHealthResponse.Type;

export const DeviceIdentityRevokeResponse = Schema.Struct({
  status: Schema.Literal("ok"),
  /** Number of identity certificates that were active and are now revoked. */
  revoked: Schema.Number,
});

export const DeviceActionResponse = Schema.Struct({
  status: Schema.Literal("ok"),
  /** Present for a lock command so the administrator can unlock the device. */
  pin: Schema.optional(Schema.String),
  /** The command that was queued, or the still-active duplicate that was reused. */
  commandId: Schema.optional(Schema.String),
  /** True when an identical command was already queued or in flight. */
  deduplicated: Schema.optional(Schema.Boolean),
  /**
   * Activation Lock caveat for an erase. Apple cannot confirm Activation Lock
   * is clear, so the dashboard must not imply that it is.
   */
  activationLockWarning: Schema.optional(Schema.String),
  /**
   * What the queued Return to Service erase carries. Present only for that
   * action, so the dashboard can explain exactly what the device will keep.
   */
  returnToService: Schema.optional(
    Schema.Struct({
      wifiProfileIncluded: Schema.Boolean,
      enrollmentProfileIncluded: Schema.Boolean,
      bootstrapTokenIncluded: Schema.Boolean,
      /** True when the device's ADE assignment supplies the profile. */
      automatedDeviceEnrollment: Schema.Boolean,
    }),
  ),
  /**
   * What a Windows Fresh Start will do. The mode is explicit so the dashboard
   * cannot imply that user files survive when they will not.
   */
  freshStart: Schema.optional(
    Schema.Struct({
      mode: Schema.Literals(["retain-user-data", "remove-user-data"]),
      retainUserData: Schema.Boolean,
      /** Set when the device returns to OOBE and must enrol again. */
      warning: Schema.optional(Schema.NullOr(Schema.String)),
    }),
  ),
  /** The diagnostic archive request created by `collect-diagnostics`. */
  diagnostics: Schema.optional(
    Schema.Struct({
      archiveId: ArchiveId.schema,
      expiresAt: Schema.String,
    }),
  ),
});

export const DeviceActionRequest = Schema.Struct({
  action: Schema.optional(DeviceActionName),
  /**
   * The name to write to an Apple device's own `DeviceName`. Required by
   * `set-device-name`; it does not change the management name.
   */
  deviceName: Schema.optional(Schema.String),
  /**
   * The message to show on the lock screen. Required by
   * `set-lock-screen-message`; it is also stored as the device's override.
   */
  lockScreenMessage: Schema.optional(Schema.String),
  /** Append the device's asset tag to the message as `AssetTagInformation`. */
  lockScreenIncludeAssetTag: Schema.optional(Schema.Boolean),
  /** Lost Mode message and companion fields for `start-lost-mode`. */
  lostModeMessage: Schema.optional(Schema.String),
  lostModePhone: Schema.optional(Schema.String),
  lostModeFootnote: Schema.optional(Schema.String),
  manifestUrl: Schema.optional(Schema.String),
  iTunesStoreId: Schema.optional(Schema.Number),
  /** New Recovery Lock password; generated when omitted. */
  recoveryLockPassword: Schema.optional(Schema.String),
  /**
   * Windows Fresh Start: `true` keeps user files, `false` removes everything.
   * Required by `fresh-start` so the retention choice is never implicit.
   */
  freshStartRetainUserData: Schema.optional(Schema.Boolean),
  /**
   * `ScheduleOSUpdate` install action. `InstallASAP` is immediate; use
   * `InstallLater` with a deadline to let the user postpone the restart.
   */
  osUpdateInstallAction: Schema.optional(
    Schema.Literals([
      "Default",
      "InstallASAP",
      "InstallLater",
      "NotifyOnly",
      "InstallForceRestart",
    ]),
  ),
  /** Apple's ProductKey from `AvailableOSUpdates`; omitted schedules all. */
  osUpdateProductKey: Schema.optional(Schema.String),
  /**
   * Marks a `sync` as the OS-update bulk apply for a DDM-managed Apple
   * device. The server validates that the tenant rule actually delivers the
   * declaration, then records the mechanism in the audit trail so a bulk
   * apply is distinguishable from a manual sync.
   */
  osUpdateMechanism: Schema.optional(Schema.Literals(["ddm-software-update"])),
  /**
   * ISO-8601 deadline for `InstallLater`. Apple has no absolute deadline, so
   * the server converts this into a bounded `MaxUserDeferrals` count.
   */
  osUpdateDeadline: Schema.optional(Schema.String),
});

export const PatchDeviceRequest = Schema.Struct({
  name: Schema.optional(Schema.String),
  notes: Schema.optional(NullableString),
  assetTag: Schema.optional(NullableString),
  /**
   * Opt into "Apply name to device with each sync". Turning it on does not
   * queue anything by itself; the dashboard follows the save with a
   * `set-device-name` command. Turning it off stops check-in re-applies.
   */
  applyNameToDevice: Schema.optional(Schema.Boolean),
  /**
   * Clear the per-device lock screen override so the policy default applies
   * again. Setting a message here does not queue a command; use the
   * `set-lock-screen-message` action for that.
   */
  lockScreenMessage: Schema.optional(NullableString),
  /** Clear or set the per-device asset-tag choice independently of the message. */
  lockScreenIncludeAssetTag: Schema.optional(Schema.NullOr(Schema.Boolean)),
});

/** One Apple per-user channel action. */
export const AppleUserActionRequest = Schema.Struct({
  action: AppleUserActionName,
});

export const AppleUserActionResponse = Schema.Struct({
  status: Schema.Literal("ok"),
  /** The command queued for the user channel (absent for `sync`). */
  commandId: Schema.optional(Schema.String),
  /** True when an identical user-channel command was already in flight. */
  deduplicated: Schema.optional(Schema.Boolean),
});
