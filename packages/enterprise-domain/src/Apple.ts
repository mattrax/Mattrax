import { DeviceId } from "@mattrax/crypto";
import { Schema } from "effect";
import { NullableString } from "./Errors.js";

export const AppleBusinessManagerStatus = Schema.Literals(["unconfigured", "active", "error"]);

export type AppleBusinessManagerStatus = typeof AppleBusinessManagerStatus.Type;

export const AppleBusinessManagerInfo = Schema.Struct({
  configured: Schema.Boolean,
  status: AppleBusinessManagerStatus,
  /** `abm_api` for the current OAuth API account; `legacy_dep` for a `.p7m` token. */
  credentialType: Schema.optional(NullableString),
  appleOrgId: Schema.optional(NullableString),
  appleOrgName: Schema.optional(NullableString),
  tokenExpiresAt: Schema.optional(NullableString),
  /** ABM device management service used for automatic assignment. */
  mdmServerId: Schema.optional(NullableString),
  /** Stable ADE enrollment profile UUID for this tenant. */
  profileUuid: Schema.optional(NullableString),
  /**
   * Stable URL to register as the ADE profile's `url`. Setup Assistant POSTs a
   * signed MachineInfo here and receives the tenant's MDM enrollment profile.
   */
  enrollmentUrl: Schema.optional(NullableString),
  lastSyncedAt: Schema.optional(NullableString),
  lastError: Schema.optional(NullableString),
  deviceCount: Schema.Number,
  assignedCount: Schema.Number,
  createdAt: Schema.optional(NullableString),
  updatedAt: Schema.optional(NullableString),
});

export type AppleBusinessManagerInfo = typeof AppleBusinessManagerInfo.Type;

/**
 * Upload an ABM API private key (`.pem`) with its Client ID/Key ID, a JSON
 * credential bundle, or a legacy `.p7m` DEP server token. `content` may be raw
 * text or base64; binary `.p7m` uploads should set `encoding = "base64"`.
 */
export const UploadAppleBusinessManagerTokenRequest = Schema.Struct({
  content: Schema.String,
  encoding: Schema.optional(Schema.Literals(["text", "base64"])),
  fileName: Schema.optional(Schema.String),
  clientId: Schema.optional(Schema.String),
  keyId: Schema.optional(Schema.String),
  teamId: Schema.optional(Schema.String),
  orgId: Schema.optional(Schema.String),
  orgName: Schema.optional(Schema.String),
  scope: Schema.optional(Schema.Literals(["business.api", "school.api"])),
});

export type UploadAppleBusinessManagerTokenRequest =
  typeof UploadAppleBusinessManagerTokenRequest.Type;

export const AppleBusinessManagerSyncResponse = Schema.Struct({
  devices: Schema.Number,
  assigned: Schema.Number,
  unassigned: Schema.Number,
  removed: Schema.Number,
  lastSyncedAt: Schema.String,
});

export type AppleBusinessManagerSyncResponse = typeof AppleBusinessManagerSyncResponse.Type;

export const AbmDeviceInfo = Schema.Struct({
  serial: Schema.String,
  model: Schema.optional(NullableString),
  deviceFamily: Schema.optional(NullableString),
  os: Schema.optional(NullableString),
  profileStatus: Schema.String,
  assignedProfileUuid: Schema.optional(NullableString),
  enrollmentState: Schema.String,
  assignedServerId: Schema.optional(NullableString),
  lastSeenAt: Schema.optional(NullableString),
  updatedAt: Schema.String,
});

export type AbmDeviceInfo = typeof AbmDeviceInfo.Type;

export const AbmDevicesResponse = Schema.Struct({ devices: Schema.Array(AbmDeviceInfo) });

export type AbmDevicesResponse = typeof AbmDevicesResponse.Type;

export const AbmAssignDeviceResponse = Schema.Struct({
  status: Schema.Literal("ok"),
  serial: Schema.String,
  mdmServerId: Schema.String,
  activityId: Schema.optional(NullableString),
});

export type AbmAssignDeviceResponse = typeof AbmAssignDeviceResponse.Type;

export const AbmProfileUrlResponse = Schema.Struct({
  serial: Schema.String,
  profileUuid: Schema.String,
  url: Schema.String,
  expiresAt: Schema.String,
});

export type AbmProfileUrlResponse = typeof AbmProfileUrlResponse.Type;

// ─── Apple School Manager ────────────────────────────────────────

/** Shared iPad settings stored on the ASM configuration. */
export const AsmSharedIpadSettings = Schema.Struct({
  /** Expected resident users; `null` keeps Apple's default (10). */
  maximumUsers: Schema.NullOr(Schema.Number),
  temporarySessionOnly: Schema.Boolean,
  /** Inactivity timeout in seconds; `null` uses Apple's default. */
  temporarySessionTimeoutSeconds: Schema.NullOr(Schema.Number),
  guestSessionAllowed: Schema.Boolean,
  /** @deprecated Kept for API compatibility; not delivered to devices. */
  allowIcloud: Schema.Boolean,
});

export type AsmSharedIpadSettings = typeof AsmSharedIpadSettings.Type;

export const AsmRosterCounts = Schema.Struct({
  users: Schema.Number,
  classes: Schema.Number,
});

export type AsmRosterCounts = typeof AsmRosterCounts.Type;

/**
 * Apple School Manager state.
 *
 * `status` is the device/API credential health; `rosterStatus` is the separate
 * Roster API health. A tenant can connect devices without rosters (or the
 * reverse), and the UI says which half is missing rather than showing a single
 * misleading "configured" flag.
 */
export const AppleSchoolManagerInfo = Schema.Struct({
  configured: Schema.Boolean,
  status: AppleBusinessManagerStatus,
  apiConfigured: Schema.Boolean,
  apiCredentialExpiresAt: Schema.optional(NullableString),
  appleOrgId: Schema.optional(NullableString),
  appleOrgName: Schema.optional(NullableString),
  mdmServerId: Schema.optional(NullableString),
  profileUuid: Schema.optional(NullableString),
  /** Shared ADE enrollment URL. ASM devices use the same endpoint as ABM. */
  enrollmentUrl: Schema.optional(NullableString),
  lastSyncedAt: Schema.optional(NullableString),
  lastError: Schema.optional(NullableString),
  deviceCount: Schema.Number,
  assignedCount: Schema.Number,
  rosterConfigured: Schema.Boolean,
  rosterStatus: AppleBusinessManagerStatus,
  rosterOrgId: Schema.optional(NullableString),
  rosterOrgName: Schema.optional(NullableString),
  rosterLastSyncedAt: Schema.optional(NullableString),
  rosterLastAttemptedAt: Schema.optional(NullableString),
  rosterLastError: Schema.optional(NullableString),
  rosterCounts: Schema.optional(Schema.NullOr(AsmRosterCounts)),
  educationEnabled: Schema.Boolean,
  sharedIpadSettings: Schema.optional(Schema.NullOr(AsmSharedIpadSettings)),
  createdAt: Schema.optional(NullableString),
  updatedAt: Schema.optional(NullableString),
});

export type AppleSchoolManagerInfo = typeof AppleSchoolManagerInfo.Type;

/** Upload an ASM API account (`school.api` scope) or Roster OAuth grant. */
export const UploadAsmApiCredentialRequest = Schema.Struct({
  content: Schema.String,
  encoding: Schema.optional(Schema.Literals(["text", "base64"])),
  fileName: Schema.optional(Schema.String),
  clientId: Schema.optional(Schema.String),
  keyId: Schema.optional(Schema.String),
  teamId: Schema.optional(Schema.String),
  orgId: Schema.optional(Schema.String),
  orgName: Schema.optional(Schema.String),
});

export type UploadAsmApiCredentialRequest = typeof UploadAsmApiCredentialRequest.Type;

export const UploadAsmRosterCredentialRequest = Schema.Struct({
  content: Schema.String,
  encoding: Schema.optional(Schema.Literals(["text", "base64"])),
  fileName: Schema.optional(Schema.String),
  clientId: Schema.optional(Schema.String),
  clientSecret: Schema.optional(Schema.String),
  refreshToken: Schema.optional(Schema.String),
  orgId: Schema.optional(Schema.String),
  orgName: Schema.optional(Schema.String),
});

export type UploadAsmRosterCredentialRequest = typeof UploadAsmRosterCredentialRequest.Type;

export const AsmSyncResponse = Schema.Struct({
  devices: Schema.Number,
  assigned: Schema.Number,
  unassigned: Schema.Number,
  removed: Schema.Number,
  lastSyncedAt: Schema.String,
});

export type AsmSyncResponse = typeof AsmSyncResponse.Type;

export const AsmRosterSyncResponse = Schema.Struct({
  users: Schema.Number,
  classes: Schema.Number,
  changedUsers: Schema.Number,
  boundChannels: Schema.Number,
  duplicates: Schema.Number,
  skipped: Schema.Number,
  lastSyncedAt: Schema.String,
});

export type AsmRosterSyncResponse = typeof AsmRosterSyncResponse.Type;

export const AsmDeviceInfo = Schema.Struct({
  serial: Schema.String,
  model: Schema.optional(NullableString),
  deviceFamily: Schema.optional(NullableString),
  os: Schema.optional(NullableString),
  profileStatus: Schema.String,
  assignedProfileUuid: Schema.optional(NullableString),
  enrollmentState: Schema.String,
  assignedServerId: Schema.optional(NullableString),
  lastSeenAt: Schema.optional(NullableString),
  updatedAt: Schema.String,
});

export type AsmDeviceInfo = typeof AsmDeviceInfo.Type;

export const AsmDevicesResponse = Schema.Struct({ devices: Schema.Array(AsmDeviceInfo) });

export type AsmDevicesResponse = typeof AsmDevicesResponse.Type;

export const AsmAssignDeviceResponse = Schema.Struct({
  status: Schema.Literal("ok"),
  serial: Schema.String,
  mdmServerId: Schema.String,
  activityId: Schema.optional(NullableString),
});

export type AsmAssignDeviceResponse = typeof AsmAssignDeviceResponse.Type;

export const AsmProfileUrlResponse = Schema.Struct({
  serial: Schema.String,
  profileUuid: Schema.String,
  url: Schema.String,
  expiresAt: Schema.String,
});

export type AsmProfileUrlResponse = typeof AsmProfileUrlResponse.Type;

export const AsmEducationSettingsRequest = Schema.Struct({
  enabled: Schema.Boolean,
  sharedIpad: Schema.optional(
    Schema.Struct({
      maximumUsers: Schema.optional(Schema.NullOr(Schema.Number)),
      temporarySessionOnly: Schema.optional(Schema.Boolean),
      temporarySessionTimeoutSeconds: Schema.optional(Schema.NullOr(Schema.Number)),
      guestSessionAllowed: Schema.optional(Schema.Boolean),
      allowIcloud: Schema.optional(Schema.Boolean),
    }),
  ),
});

export type AsmEducationSettingsRequest = typeof AsmEducationSettingsRequest.Type;
/**
 * Validate an explicit Apple Account used for Apps & Books user assignment.
 *
 * Managed Apple Accounts and personal Apple Accounts registered for volume
 * purchasing are address-shaped, so the check is deliberately the same loose
 * email shape the directory accepts. Null/empty clears the override and falls
 * back to the person's directory email.
 */
export const appleAccountProblem = (value: string | null | undefined): string | null => {
  const account = value?.trim() ?? "";

  if (!account) return null;

  if (account.length > 320) return "An Apple Account cannot be longer than 320 characters.";

  if (!/^[^\s@]+@[^\s@]+\.[^\s@]+$/.test(account))
    return "Enter an Apple Account address, for example name@school.example.";

  return null;
};

/** Apple Apps and Books (VPP) token/licence state for one tenant. */
export const VppStatus = Schema.Literals(["unconfigured", "active", "error"]);

export type VppStatus = typeof VppStatus.Type;

export const VppInfo = Schema.Struct({
  configured: Schema.Boolean,
  status: VppStatus,
  appleOrgId: Schema.optional(NullableString),
  tokenExpiresAt: Schema.optional(NullableString),
  lastSyncedAt: Schema.optional(NullableString),
  lastError: Schema.optional(NullableString),
  assets: Schema.Number,
  totalLicenses: Schema.Number,
  availableLicenses: Schema.Number,
  assignedLicenses: Schema.Number,
  createdAt: Schema.optional(NullableString),
  updatedAt: Schema.optional(NullableString),
});

export type VppInfo = typeof VppInfo.Type;

export const UploadVppTokenRequest = Schema.Struct({
  content: Schema.String,
  encoding: Schema.optional(Schema.Literals(["text", "base64"])),
  fileName: Schema.optional(Schema.String),
});

export type UploadVppTokenRequest = typeof UploadVppTokenRequest.Type;

export const VppSyncResponse = Schema.Struct({
  assets: Schema.Number,
  totalLicenses: Schema.Number,
  availableLicenses: Schema.Number,
  assignedLicenses: Schema.Number,
  lastSyncedAt: Schema.String,
});

export type VppSyncResponse = typeof VppSyncResponse.Type;

export const VppAssetInfo = Schema.Struct({
  adamId: Schema.String,
  name: Schema.String,
  bundleId: Schema.optional(NullableString),
  totalLicenses: Schema.Number,
  availableLicenses: Schema.Number,
  assignedLicenses: Schema.Number,
  retiredLicenses: Schema.Number,
  pricingParam: Schema.optional(NullableString),
  deviceAssignable: Schema.Boolean,
  revocable: Schema.Boolean,
  productType: Schema.optional(NullableString),
  supportedPlatforms: Schema.optional(Schema.Array(Schema.String)),
  lastSyncedAt: Schema.optional(NullableString),
});

export type VppAssetInfo = typeof VppAssetInfo.Type;

/**
 * Seat accounting for one Apps & Books app.
 *
 * Apple reports its own assigned count, which can lag the local rows; a tenant
 * can also hold local assignments that exceed a reduced purchase. The fleet
 * view therefore uses the larger of the two as "assigned" and exposes the
 * excess instead of hiding it by clamping availability.
 */
export const VPP_UNLIMITED_LICENCES = 2_147_483_647;

export const vppSeatCounts = (input: {
  readonly totalLicenses: number;
  readonly reportedAssigned: number;
  readonly deviceSeats: number;
  readonly userAssignedSeats: number;
  readonly pendingSeats: number;
  readonly appleAvailableLicenses: number;
  readonly retiredLicenses: number;
}) => {
  const unlimited = input.totalLicenses >= VPP_UNLIMITED_LICENCES;
  const settledSeats = Math.max(0, input.reportedAssigned);
  const localSettled =
    Math.max(0, input.deviceSeats) + Math.max(0, input.userAssignedSeats);
  const assignedSeats = Math.max(settledSeats, localSettled) + Math.max(0, input.pendingSeats);

  return {
    assignedSeats,
    // The stored pool is the single source of truth: reservations decrement it
    // and releases increment it. Apple's sync writes the raw count, so do not
    // subtract pending a second time here.
    availableSeats: unlimited
      ? VPP_UNLIMITED_LICENCES
      : Math.min(
          Math.max(0, input.appleAvailableLicenses),
          Math.max(0, input.totalLicenses - assignedSeats),
        ),
    overAllocatedSeats: unlimited ? 0 : Math.max(0, assignedSeats - input.totalLicenses),
    unlimited,
    retiredLicenses: Math.max(0, input.retiredLicenses),
  };
};

export const VppAssetsResponse = Schema.Struct({ assets: Schema.Array(VppAssetInfo) });

export type VppAssetsResponse = typeof VppAssetsResponse.Type;

/** A user holding an active Apps & Books seat, named in the fleet view. */
export const VppFleetHolder = Schema.Struct({
  userId: Schema.String,
  userName: Schema.optional(NullableString),
  userEmail: Schema.String,
  appleAccount: Schema.optional(NullableString),
  clientUserId: Schema.optional(NullableString),
  state: Schema.String,
});

export type VppFleetHolder = typeof VppFleetHolder.Type;

/** One app's seat accounting plus the people holding its user seats. */
export const VppFleetAsset = Schema.Struct({
  adamId: Schema.String,
  name: Schema.String,
  bundleId: Schema.optional(NullableString),
  totalLicenses: Schema.Number,
  assignedSeats: Schema.Number,
  availableSeats: Schema.Number,
  overAllocatedSeats: Schema.Number,
  retiredLicenses: Schema.Number,
  /** Apple reports INT_MAX for an unlimited pool. */
  unlimited: Schema.Boolean,
  deviceAssignable: Schema.Boolean,
  revocable: Schema.Boolean,
  /** Number of holders before the page window. */
  userCount: Schema.Number,
  usersTruncated: Schema.Boolean,
  users: Schema.Array(VppFleetHolder),
});

export type VppFleetAsset = typeof VppFleetAsset.Type;

export const VppFleetResponse = Schema.Struct({
  /** Apps & Books location (token organisation name), shared by every asset. */
  location: Schema.optional(NullableString),
  totalLicenses: Schema.Number,
  assignedSeats: Schema.Number,
  availableSeats: Schema.Number,
  overAllocatedSeats: Schema.Number,
  assets: Schema.Array(VppFleetAsset),
});

export type VppFleetResponse = typeof VppFleetResponse.Type;

/** Bounds the per-asset holder page in the fleet response. */
export const VppFleetQuery = Schema.Struct({
  holdersLimit: Schema.optional(Schema.Number),
  holdersOffset: Schema.optional(Schema.Number),
});

export type VppFleetQuery = typeof VppFleetQuery.Type;

export const VppInstallRequest = Schema.Struct({
  /** Device ids (not serials) to install on. */
  devices: Schema.optional(Schema.Array(Schema.String)),
  /** Group ids whose devices should receive the app. */
  groups: Schema.optional(Schema.Array(Schema.String)),
});

export type VppInstallRequest = typeof VppInstallRequest.Type;

export const VppInstallResponse = Schema.Struct({
  status: Schema.Literal("ok"),
  assigned: Schema.Number,
  queued: Schema.Number,
  skipped: Schema.Number,
  failed: Schema.Number,
  message: Schema.optional(Schema.String),
});

export type VppInstallResponse = typeof VppInstallResponse.Type;

export const VppReleaseRequest = Schema.Struct({
  devices: Schema.Array(Schema.String),
});

export type VppReleaseRequest = typeof VppReleaseRequest.Type;

export const VppReleaseResponse = Schema.Struct({
  status: Schema.Literal("ok"),
  released: Schema.Number,
  failed: Schema.Number,
  message: Schema.optional(Schema.String),
});

export type VppReleaseResponse = typeof VppReleaseResponse.Type;

export const VppAssignmentInfo = Schema.Struct({
  deviceId: DeviceId.schema,
  serial: Schema.String,
  adamId: Schema.String,
  state: Schema.String,
  eventId: Schema.optional(NullableString),
  lastError: Schema.optional(NullableString),
  updatedAt: Schema.String,
});

export type VppAssignmentInfo = typeof VppAssignmentInfo.Type;

/** A licence associated with a directory person's Apple Account. */
export const VppUserAssignmentInfo = Schema.Struct({
  userId: Schema.String,
  userName: Schema.optional(NullableString),
  userEmail: Schema.String,
  /** The Apple Account sent to Apple for this seat; null on a failed attempt. */
  clientUserId: Schema.NullOr(Schema.String),
  adamId: Schema.String,
  /** Catalogue name for the asset, when a catalogue entry matches the adamId. */
  applicationName: Schema.optional(NullableString),
  state: Schema.String,
  eventId: Schema.optional(NullableString),
  lastError: Schema.optional(NullableString),
  updatedAt: Schema.String,
});

export type VppUserAssignmentInfo = typeof VppUserAssignmentInfo.Type;

export const VppAssignmentsResponse = Schema.Struct({
  assignments: Schema.Array(VppAssignmentInfo),
  userAssignments: Schema.Array(VppUserAssignmentInfo),
});

export const VppAssignUsersRequest = Schema.Struct({
  /** Directory person ids to associate a licence with. */
  users: Schema.optional(Schema.Array(Schema.String)),
  /** Directory group ids whose active members should receive a licence. */
  userGroups: Schema.optional(Schema.Array(Schema.String)),
});

export type VppAssignUsersRequest = typeof VppAssignUsersRequest.Type;

export const VppAssignUsersResponse = Schema.Struct({
  status: Schema.Literal("ok"),
  assigned: Schema.Number,
  /** Seats reserved and accepted by Apple, waiting for its asynchronous event. */
  pending: Schema.optional(Schema.Number),
  queued: Schema.Number,
  skipped: Schema.Number,
  failed: Schema.Number,
  message: Schema.optional(Schema.String),
});

export type VppAssignUsersResponse = typeof VppAssignUsersResponse.Type;

export const VppReleaseUsersRequest = Schema.Struct({
  users: Schema.Array(Schema.String),
});

export type VppReleaseUsersRequest = typeof VppReleaseUsersRequest.Type;

export const VppReleaseUsersResponse = Schema.Struct({
  status: Schema.Literal("ok"),
  released: Schema.Number,
  failed: Schema.Number,
  message: Schema.optional(Schema.String),
});

export type VppReleaseUsersResponse = typeof VppReleaseUsersResponse.Type;
