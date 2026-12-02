import { Effect, Schema } from "effect";
import { PlistValue, serializePlist } from "@mattrax/plist";

/**
 * Apple's Shared iPad settings.
 *
 * Apple does not expose these keys on a configuration-profile payload. The
 * supported interface is the MDM `Settings` command, whose
 * `SharedDeviceConfiguration` item carries the numeric and session values
 * (Apple device-management `mdm/commands/settings.yaml`). Guest sessions and
 * iCloud access are managed by the Restrictions payload, so they are compiled
 * into a small per-device `.mobileconfig` delivered through the normal
 * `InstallProfile` pipeline.
 */
export type SharedIpadSettings = {
  readonly maximumUsers: number | null;
  readonly temporarySessionOnly: boolean;
  readonly temporarySessionTimeoutSeconds: number | null;
  readonly guestSessionAllowed: boolean;
  readonly allowIcloud: boolean;
};

export const SHARED_DEVICE_CONFIGURATION_ITEM = "SharedDeviceConfiguration";

export const SHARED_IPAD_RESTRICTIONS_PROFILE_PREFIX = "app.mattrax.sharedipad.";

export const sharedIpadRestrictionsProfileIdentifier = (deviceId: string) =>
  `${SHARED_IPAD_RESTRICTIONS_PROFILE_PREFIX}${deviceId}`;

/** The subset of Apple's SharedDeviceConfiguration item this tenant models. */
export type SharedDeviceConfigurationItem = {
  readonly Item: typeof SHARED_DEVICE_CONFIGURATION_ITEM;
  /** Apple `ResidentUsers`: expected number of cached users. */
  readonly ResidentUsers?: number;
  /** Apple `TemporarySessionOnly`: guest sessions become the only sign-in. */
  readonly TemporarySessionOnly?: boolean;
  /** Apple `TemporarySessionTimeout`: seconds of inactivity, minimum 30. */
  readonly TemporarySessionTimeout?: number;
};

/**
 * Compile tenant settings into the `Settings` command Apple accepts.
 *
 * Unset numeric values are omitted so Apple keeps the device's existing value
 * or its documented default. The boolean is always explicit: a tenant that
 * turned temporary sessions off must send `false`, not rely on a default.
 *
 * Apple has no `UserSessionTimeout` value in this tenant model, and no
 * guest/iCloud keys in `SharedDeviceConfiguration`; those live in the
 * restrictions profile below. Do not invent keys Apple does not define.
 */
export type SharedDeviceConfigurationSettings = {
  readonly Settings: ReadonlyArray<SharedDeviceConfigurationItem>;
};

export const buildSharedDeviceConfigurationSettings = (
  settings: SharedIpadSettings,
): SharedDeviceConfigurationSettings => ({
  Settings: [
    {
      Item: SHARED_DEVICE_CONFIGURATION_ITEM,
      TemporarySessionOnly: settings.temporarySessionOnly,
      ...(settings.maximumUsers === null ? {} : { ResidentUsers: settings.maximumUsers }),
      ...(settings.temporarySessionTimeoutSeconds === null
        ? {}
        : { TemporarySessionTimeout: settings.temporarySessionTimeoutSeconds }),
    },
  ],
});

/** Read the SharedDeviceConfiguration item from a queued `Settings` payload. */
export const sharedDeviceConfigurationFromSettingsPayload = (
  payload: Schema.Json | null | undefined,
): SharedDeviceConfigurationItem | undefined => {
  if (!Schema.is(Schema.JsonObject)(payload)) return undefined;

  const settings = payload["Settings"];

  if (!Array.isArray(settings)) return undefined;

  for (const item of settings) {
    if (!Schema.is(Schema.JsonObject)(item)) continue;
    if (item["Item"] !== SHARED_DEVICE_CONFIGURATION_ITEM) continue;

    return item as SharedDeviceConfigurationItem;
  }

  return undefined;
};

/**
 * iCloud service restrictions. Apple's Restrictions payload has no single
 * "iCloud" switch, so the tenant's one checkbox maps to the documented
 * iCloud-backed service keys.
 */
export const SHARED_IPAD_ICLOUD_RESTRICTION_KEYS = [
  "allowCloudAddressBook",
  "allowCloudBackup",
  "allowCloudBookmarks",
  "allowCloudCalendar",
  "allowCloudDesktopAndDocuments",
  "allowCloudDocumentSync",
  "allowCloudFreeform",
  "allowCloudKeychainSync",
  "allowCloudMail",
  "allowCloudNotes",
  "allowCloudPhotoLibrary",
  "allowCloudReminders",
] as const;

const stableUuid = async (value: string): Promise<string> => {
  const digest = new Uint8Array(
    await crypto.subtle.digest("SHA-256", new TextEncoder().encode(value)),
  ).slice(0, 16);

  digest[6] = (digest[6] & 0x0f) | 0x50;
  digest[8] = (digest[8] & 0x3f) | 0x80;
  const hex = Array.from(digest, (byte) => byte.toString(16).padStart(2, "0")).join("");

  return `${hex.slice(0, 8)}-${hex.slice(8, 12)}-${hex.slice(12, 16)}-${hex.slice(16, 20)}-${hex.slice(20)}`;
};

type SharedIpadRestrictions = {
  readonly allowSharedDeviceTemporarySession: boolean;
} & {
  readonly [Key in (typeof SHARED_IPAD_ICLOUD_RESTRICTION_KEYS)[number]]: boolean;
};

const encoder = new TextEncoder();

/**
 * Build the per-device restrictions profile for the settings Apple's Settings
 * command cannot carry: guest sessions and iCloud access.
 */
export const buildSharedIpadRestrictionsProfile = async (input: {
  readonly deviceId: string;
  readonly settings: SharedIpadSettings;
}): Promise<{
  readonly identifier: string;
  readonly policyId: string;
  readonly kind: string;
  readonly content: Uint8Array;
  readonly contentType: string;
}> => {
  const identifier = sharedIpadRestrictionsProfileIdentifier(input.deviceId);
  const restrictions = Object.fromEntries([
    ["allowSharedDeviceTemporarySession", input.settings.guestSessionAllowed],
    ...SHARED_IPAD_ICLOUD_RESTRICTION_KEYS.map((key) => [key, input.settings.allowIcloud]),
  ]) as SharedIpadRestrictions;

  const payload = {
    PayloadType: "com.apple.applicationaccess",
    PayloadIdentifier: `${identifier}.restrictions`,
    PayloadUUID: await stableUuid(`mattrax:${identifier}:restrictions`),
    PayloadVersion: 1,
    PayloadDisplayName: "Shared iPad restrictions",
    ...restrictions,
  };

  const plist = await Effect.runPromise(
    serializePlist(
      Schema.decodeUnknownSync(PlistValue)({
        PayloadContent: [payload],
        PayloadDisplayName: "Mattrax Shared iPad restrictions",
        PayloadIdentifier: identifier,
        PayloadOrganization: "Mattrax",
        PayloadType: "Configuration",
        PayloadUUID: await stableUuid(`mattrax:${identifier}`),
        PayloadVersion: 1,
      }),
    ),
  );

  return {
    identifier,
    policyId: "shared-ipad",
    kind: "shared-ipad-restrictions",
    content: encoder.encode(plist),
    contentType: "application/x-apple-aspen-config",
  };
};
