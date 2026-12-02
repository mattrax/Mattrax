import { ApplicationId, DeviceId, GroupId, InstallerId } from "@mattrax/crypto";
import { Schema } from "effect";
import { DeviceRelation } from "./Group.js";
import { GroupRelation } from "./Group.js";
import { NullableString } from "./Errors.js";

import { ApplicationAvailability } from "./appleStorefront.js";
import { CatalogueDeviceState, CatalogueDeviceStateCounts } from "./catalogueState.js";

export { ApplicationAvailability };

export const ApplicationPlatform = Schema.Literals(["apple", "win", "android"]);

export type ApplicationPlatform = typeof ApplicationPlatform.Type;

export const ApplicationSource = Schema.Literals(["manifest", "store", "upload"]);

export type ApplicationSource = typeof ApplicationSource.Type;

/**
 * How a Windows package is delivered.
 *
 * - `msi`  EnterpriseDesktopAppManagement (OMA-DM)
 * - `msix` / `appx`  EnterpriseModernAppManagement HostedInstall
 * - `store`  EnterpriseModernAppManagement StoreInstall
 * - `win32`  an .exe package run by the mattraxd agent
 *
 * Windows MDM has no CSP that runs an installer, so Win32 commands are queued
 * for the on-device agent rather than delivered over SyncML.
 */
export const WindowsPackageKind = Schema.Literals(["msi", "msix", "appx", "store", "win32"]);

export type WindowsPackageKind = typeof WindowsPackageKind.Type;

/** Device or user context for a packaged Windows app. */
export const WindowsInstallContext = Schema.Literals(["system", "user"]);

export type WindowsInstallContext = typeof WindowsInstallContext.Type;

/**
 * How a Win32 package proves it is installed.
 *
 * Detection is evaluated by the on-device executor. Windows MDM has no way to
 * run it, so the rules are stored and shown in the dashboard rather than
 * silently ignored.
 */
export const WindowsDetectionRule = Schema.Struct({
  type: Schema.Literals(["file", "registry", "msi"]),
  /** File path for `file` rules. Environment variables are expanded by the agent. */
  path: Schema.optional(NullableString),
  /** Registry path, for example `HKLM\\Software\\Vendor\\Product`. */
  key: Schema.optional(NullableString),
  valueName: Schema.optional(NullableString),
  /** MSI ProductCode for `msi` rules. */
  productCode: Schema.optional(NullableString),
  /** Whether the file/key/value must exist. Defaults to true. */
  exists: Schema.optional(Schema.NullOr(Schema.Boolean)),
  /** Optional value comparison for registry rules. */
  equals: Schema.optional(NullableString),
  /** Optional minimum file version for `file` rules. */
  version: Schema.optional(NullableString),
});

export type WindowsDetectionRule = typeof WindowsDetectionRule.Type;

export const ApplicationInstallerRow = Schema.Struct({
  id: InstallerId.schema,
  platform: ApplicationPlatform,
  source: ApplicationSource,
  bundleId: Schema.optional(NullableString),
  version: Schema.optional(NullableString),
  manifestUrl: Schema.optional(NullableString),
  storeId: Schema.optional(NullableString),
  fileName: Schema.optional(NullableString),
  contentType: Schema.optional(NullableString),
  size: Schema.optional(Schema.NullOr(Schema.Number)),
  sha256: Schema.optional(NullableString),
  /** Minimum device OS version this installer supports. */
  minOsVersion: Schema.optional(NullableString),
  /** Capability the device must report, e.g. `vpp` or `msi`. */
  requiredCapability: Schema.optional(NullableString),
  /** Windows delivery mechanism. Absent on non-Windows rows and legacy data. */
  windowsKind: Schema.optional(Schema.NullOr(WindowsPackageKind)),
  /** Win32 install command run by the on-device executor. */
  installCommand: Schema.optional(NullableString),
  /** Win32 uninstall command run by the on-device executor. */
  uninstallCommand: Schema.optional(NullableString),
  /** Packaged-app install context (`system` = device, `user` = user). */
  installContext: Schema.optional(Schema.NullOr(WindowsInstallContext)),
  /** Win32 detection rules evaluated by the on-device executor. */
  detectionRules: Schema.optional(Schema.NullOr(Schema.Array(WindowsDetectionRule))),
  /** MSIX/AppX framework or dependency package URLs. */
  dependencies: Schema.optional(Schema.NullOr(Schema.Array(Schema.String))),
  /** Exit codes a Win32 installer treats as success. Defaults to [0, 3010]. */
  successReturnCodes: Schema.optional(Schema.NullOr(Schema.Array(Schema.Number))),
  priority: Schema.Number,
  /**
   * Expiry read from an uploaded `.ipa`'s embedded provisioning profile.
   * Absent when the upload is not an `.ipa` or the profile was unreadable.
   */
  provisioningExpiresAt: Schema.optional(NullableString),
  createdAt: Schema.optional(Schema.String),
  updatedAt: Schema.optional(Schema.String),
});

export type ApplicationInstallerRow = typeof ApplicationInstallerRow.Type;

export const ApplicationInstallerInput = Schema.Struct({
  /** Present when updating an existing installer. */
  id: Schema.optional(InstallerId.schema),
  platform: ApplicationPlatform,
  source: Schema.optional(ApplicationSource),
  bundleId: Schema.optional(NullableString),
  version: Schema.optional(NullableString),
  manifestUrl: Schema.optional(NullableString),
  storeId: Schema.optional(NullableString),
  minOsVersion: Schema.optional(NullableString),
  requiredCapability: Schema.optional(NullableString),
  /** Windows delivery mechanism; inferred from the file/source when omitted. */
  windowsKind: Schema.optional(Schema.NullOr(WindowsPackageKind)),
  installCommand: Schema.optional(NullableString),
  uninstallCommand: Schema.optional(NullableString),
  installContext: Schema.optional(Schema.NullOr(WindowsInstallContext)),
  detectionRules: Schema.optional(Schema.NullOr(Schema.Array(WindowsDetectionRule))),
  dependencies: Schema.optional(Schema.NullOr(Schema.Array(Schema.String))),
  successReturnCodes: Schema.optional(Schema.NullOr(Schema.Array(Schema.Number))),
  priority: Schema.optional(Schema.Number),
});

export type ApplicationInstallerInput = typeof ApplicationInstallerInput.Type;

export const ApplicationRow = Schema.Struct({
  id: ApplicationId.schema,
  name: Schema.String,
  platform: ApplicationPlatform,
  bundleId: Schema.optional(NullableString),
  version: Schema.optional(NullableString),
  source: ApplicationSource,
  manifestUrl: Schema.optional(NullableString),
  storeId: Schema.optional(NullableString),
  fileName: Schema.optional(NullableString),
  contentType: Schema.optional(NullableString),
  size: Schema.optional(Schema.NullOr(Schema.Number)),
  sha256: Schema.optional(NullableString),
  notes: Schema.optional(NullableString),
  /** Administrator-authored copy shown to end users in Self Service. */
  selfServiceDescription: Schema.optional(NullableString),
  installers: Schema.Array(ApplicationInstallerRow),
  groupsCount: Schema.optional(Schema.Number),
  /** Directory user groups assigned this application. */
  userGroupsCount: Schema.optional(Schema.Number),
  devicesCount: Schema.optional(Schema.Number),
  /**
   * Roll-up across the recorded App Store storefronts. `unknown` until an
   * availability check has run; an app no storefront carries is
   * `unavailable` and is not offered for new installs.
   */
  availability: Schema.optional(ApplicationAvailability),
  availabilityReason: Schema.optional(NullableString),
  /** Last time any storefront still carried the app. */
  lastSeenAt: Schema.optional(NullableString),
  /** Remove the app from devices that lose their assignment. */
  removeOnUnassign: Schema.optional(Schema.Boolean),
  /** Set when the application was created from the curated catalogue. */
  catalogueTitleId: Schema.optional(NullableString),
  catalogueMethodId: Schema.optional(NullableString),
  createdAt: Schema.String,
  updatedAt: Schema.String,
});

/**
 * One App Store storefront for an application.
 *
 * The numeric App Store id is global per app record, but availability differs
 * by storefront and some vendors publish separate records for different
 * markets. Keeping the mapping per region makes those cases explicit instead
 * of overwriting one id with another.
 */
export const ApplicationStorefrontRow = Schema.Struct({
  region: Schema.String,
  /** App Store track id in this storefront; null when the app is missing. */
  storeId: Schema.optional(NullableString),
  available: Schema.Boolean,
  name: Schema.optional(NullableString),
  bundleId: Schema.optional(NullableString),
  version: Schema.optional(NullableString),
  /** `lookup` rows come from Apple; `manual` rows were entered by an admin. */
  source: Schema.Literals(["lookup", "manual"]),
  lastSeenAt: Schema.optional(NullableString),
  reason: Schema.optional(NullableString),
  checkedAt: Schema.String,
});

export type ApplicationStorefrontRow = typeof ApplicationStorefrontRow.Type;

export const ApplicationStorefrontListResponse = Schema.Struct({
  availability: ApplicationAvailability,
  storefronts: Schema.Array(ApplicationStorefrontRow),
});

export type ApplicationStorefrontListResponse = typeof ApplicationStorefrontListResponse.Type;

export type ApplicationRow = typeof ApplicationRow.Type;

export const ApplicationListResponse = Schema.Struct({
  applications: Schema.Array(ApplicationRow),
  /** Applications in the whole tenant collection, ignoring the page window. */
  total: Schema.Number,
});

/**
 * A catalogue application surfaced by the command palette. It carries only the
 * fields the result row renders, not the installer/assignment detail that the
 * applications page fetches.
 */
export const ApplicationSearchRow = Schema.Struct({
  id: Schema.String,
  name: Schema.String,
  platform: ApplicationPlatform,
  /** Bundle id, package name or store id when the catalogue holds one. */
  identifier: Schema.optional(NullableString),
  /** Canonical store id, kept so store-only matches survive client filtering. */
  storeId: Schema.optional(NullableString),
});

export type ApplicationSearchRow = typeof ApplicationSearchRow.Type;

export const ApplicationNode = Schema.Struct({
  ...ApplicationRow.fields,
  groups: Schema.Array(GroupRelation),
  devices: Schema.Array(DeviceRelation),
  /** Directory user groups assigned this application. */
  userGroups: Schema.Array(GroupRelation),
  /** Devices reached directly or through any assignment (group, directory group). */
  resolvedDevicesCount: Schema.optional(Schema.Number),
  /** Per-storefront availability and id mapping, ordered by region. */
  storefronts: Schema.Array(ApplicationStorefrontRow),
  /**
   * Per-device installed/target version state for a catalogue application.
   * Empty for a hand-built application or before any inventory is reported.
   */
  catalogueDevices: Schema.optional(Schema.Array(CatalogueDeviceState)),
  /** Roll-up of `catalogueDevices`; present when this is a catalogue app. */
  catalogueSummary: Schema.optional(Schema.NullOr(CatalogueDeviceStateCounts)),
  /** Installer version the catalogue currently targets for this application. */
  catalogueTargetVersion: Schema.optional(NullableString),
});

export type ApplicationNode = typeof ApplicationNode.Type;

/**
 * Tenant backup bundle format.
 *
 * A bundle is intentionally self-contained: internal ids are exported as
 * opaque `key` values and relationships reference those keys, so an import can
 * allocate fresh ids without trusting (or colliding with) another deployment.
 * Secrets never belong in a bundle: APNs/SCEP private keys, token hashes,
 * passwords, sessions and auth proofs are excluded by construction.
 */

export const CreateApplicationRequest = Schema.Struct({
  name: Schema.String,
  /** Legacy single-installer fields; omit when `installers` is supplied. */
  platform: Schema.optional(ApplicationPlatform),
  bundleId: Schema.optional(NullableString),
  version: Schema.optional(NullableString),
  source: Schema.optional(ApplicationSource),
  manifestUrl: Schema.optional(NullableString),
  storeId: Schema.optional(NullableString),
  notes: Schema.optional(NullableString),
  /** End-user copy for the Self Service portal; never the internal notes. */
  selfServiceDescription: Schema.optional(NullableString),
  installers: Schema.optional(Schema.Array(ApplicationInstallerInput)),
  /** Remove the app from devices that lose their assignment. */
  removeOnUnassign: Schema.optional(Schema.Boolean),
});

export type CreateApplicationRequest = typeof CreateApplicationRequest.Type;

export const ApplicationStorefrontInput = Schema.Struct({
  /** ISO 3166-1 alpha-2 storefront, for example `US` or `GB`. */
  region: Schema.String,
  /** Required when `available` is true. */
  storeId: Schema.optional(NullableString),
  available: Schema.optional(Schema.Boolean),
  name: Schema.optional(NullableString),
  bundleId: Schema.optional(NullableString),
  version: Schema.optional(NullableString),
  reason: Schema.optional(NullableString),
});

export type ApplicationStorefrontInput = typeof ApplicationStorefrontInput.Type;

/** Replace the manual storefront mapping. Rows omitted from the list are removed. */
export const PatchApplicationStorefrontsRequest = Schema.Struct({
  storefronts: Schema.Array(ApplicationStorefrontInput),
});

export type PatchApplicationStorefrontsRequest = typeof PatchApplicationStorefrontsRequest.Type;

/**
 * Upper bound on regions per refresh. Each lookup has its own deadline, so an
 * uncapped list lets one request multiply the timeout by the region count.
 */
export const APP_STORE_REFRESH_MAX_REGIONS = 10;

/**
 * Regions to check; omitted means the storefronts already recorded for the app.
 * Explicit lists are capped by the service so the friendly error names the
 * limit; an implicit refresh chunks however many storefronts already exist.
 */
export const RefreshApplicationStorefrontsRequest = Schema.Struct({
  regions: Schema.optional(Schema.Array(Schema.String)),
});

export type RefreshApplicationStorefrontsRequest = typeof RefreshApplicationStorefrontsRequest.Type;

export const RemovedApplicationAssignments = Schema.Struct({
  groups: Schema.Number,
  userGroups: Schema.Number,
  devices: Schema.Number,
});

export type RemovedApplicationAssignments = typeof RemovedApplicationAssignments.Type;

export const UnlinkApplicationResult = Schema.Struct({
  status: Schema.Literal("ok"),
  removed: RemovedApplicationAssignments,
  /** The catalogue row and its install history are never deleted by an unlink. */
  retainedApplication: Schema.Boolean,
});

export type UnlinkApplicationResult = typeof UnlinkApplicationResult.Type;

export const UnlinkApplicationRequest = Schema.Struct({
  /** Free-text note recorded on the audit entry. */
  reason: Schema.optional(Schema.String),
});

export type UnlinkApplicationRequest = typeof UnlinkApplicationRequest.Type;

export const ApplicationStorefrontRefreshResult = Schema.Struct({
  ...ApplicationStorefrontListResponse.fields,
  /** Storefronts Apple could not be asked about; their rows were left untouched. */
  errors: Schema.Array(Schema.Struct({ region: Schema.String, message: Schema.String })),
  /** Present when auto-unlink removed assignments after the app went missing. */
  unlinked: Schema.optional(RemovedApplicationAssignments),
});

export type ApplicationStorefrontRefreshResult = typeof ApplicationStorefrontRefreshResult.Type;

export const PatchApplicationAssignmentsRequest = Schema.Struct({
  assign: Schema.optional(
    Schema.Struct({
      groups: Schema.optional(Schema.Array(GroupId.schema)),
      /** Directory (Entra/SCIM) user groups; members' devices receive the app. */
      userGroups: Schema.optional(Schema.Array(GroupId.schema)),
      devices: Schema.optional(Schema.Array(DeviceId.schema)),
    }),
  ),
  unassign: Schema.optional(
    Schema.Struct({
      groups: Schema.optional(Schema.Array(GroupId.schema)),
      userGroups: Schema.optional(Schema.Array(GroupId.schema)),
      devices: Schema.optional(Schema.Array(DeviceId.schema)),
    }),
  ),
});

export type PatchApplicationAssignmentsRequest = typeof PatchApplicationAssignmentsRequest.Type;

/**
 * Save an application and its assignments in one request.
 *
 * Metadata and installers are optional patches: omitted fields keep their
 * current value, and an omitted installer list keeps the current set. The
 * assignment patch is applied in the same transaction as the metadata and
 * installer writes, so a failure leaves the application exactly as it was.
 */
export const SaveApplicationRequest = Schema.Struct({
  /** The application's `updatedAt` when the caller loaded it; a mismatch is a 412. */
  expectedUpdatedAt: Schema.optional(Schema.String),
  name: Schema.optional(Schema.String),
  bundleId: Schema.optional(NullableString),
  version: Schema.optional(NullableString),
  source: Schema.optional(ApplicationSource),
  manifestUrl: Schema.optional(NullableString),
  storeId: Schema.optional(NullableString),
  notes: Schema.optional(NullableString),
  /** End-user copy for the Self Service portal; never the internal notes. */
  selfServiceDescription: Schema.optional(NullableString),
  /** Replace the installer set. Omit to keep it unchanged. */
  installers: Schema.optional(Schema.Array(ApplicationInstallerInput)),
  /** Remove the app from devices that lose their assignment. */
  removeOnUnassign: Schema.optional(Schema.Boolean),
  /** Group, directory-group and device assignment adds and removes. */
  assignments: Schema.optional(PatchApplicationAssignmentsRequest),
});

export type SaveApplicationRequest = typeof SaveApplicationRequest.Type;

export const ApplicationInstallResult = Schema.Struct({
  status: Schema.Literal("ok"),
  queued: Schema.Number,
  skipped: Schema.Number,
  message: Schema.optional(Schema.String),
});

export type ApplicationInstallResult = typeof ApplicationInstallResult.Type;

/**
 * Outcome of asking every assigned device to remove the app.
 *
 * `queued` counts devices whose removal is now tracked, `skipped` devices the
 * action did not apply to, and `failed` devices where Mattrax could not claim
 * the install (so it must not remove it) or the platform cannot remove it.
 */
export const ApplicationUninstallResult = Schema.Struct({
  status: Schema.Literal("ok"),
  queued: Schema.Number,
  skipped: Schema.Number,
  failed: Schema.optional(Schema.Number),
  message: Schema.optional(Schema.String),
});

export type ApplicationUninstallResult = typeof ApplicationUninstallResult.Type;
