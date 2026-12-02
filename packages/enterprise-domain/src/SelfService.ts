import { ApplicationId, DeviceId, ScriptId } from "@mattrax/crypto";
import { Schema } from "effect";
import { ApplicationPlatform } from "./Application.js";
import { DeviceProtocol, DeviceStatus } from "./Device.js";
import { ScriptLanguage } from "./scripts.js";
import { NullableString } from "./Errors.js";

/**
 * Tenant self-service.
 *
 * A tenant-scoped end-user catalogue. Administrators publish individual
 * catalogue applications and scripts; a signed-in member sees only the items
 * that are published *and* assigned to a device linked to them. Actions reuse
 * the existing install and script queues so deadlines, idempotency,
 * reconciliation and the device timeline keep working.
 *
 * This module is intentionally independent of the administrator catalogue
 * contracts: a self-service response never carries an unapproved title, a
 * tenant-wide device list, installers or script bodies.
 */

/** A bookmark an administrator publishes in the portal. */
export const SelfServiceLink = Schema.Struct({
  id: Schema.String,
  label: Schema.String,
  /** Absolute HTTPS URL; validated by {@link selfServiceLinkProblem}. */
  url: Schema.String,
  description: Schema.optional(NullableString),
});

export type SelfServiceLink = typeof SelfServiceLink.Type;

export const SELF_SERVICE_LINK_MAX = 20;

export const SELF_SERVICE_TITLE_MAX_LENGTH = 80;

export const SELF_SERVICE_DESCRIPTION_MAX_LENGTH = 2_000;

export const SELF_SERVICE_CATEGORY_MAX_LENGTH = 48;

/** An item with no category sits under "Other" in the portal. */
export const SELF_SERVICE_DEFAULT_CATEGORY = "Other";

/** Longest tenant slug the portal accepts in its URL. */
export const SELF_SERVICE_SLUG_MAX_LENGTH = 63;

/** The support column is a short text column, so the editor matches it. */
export const SELF_SERVICE_SUPPORT_URL_MAX_LENGTH = 255;

/** Longest bookmark URL copied into the portal. */
export const SELF_SERVICE_URL_MAX_LENGTH = 2_048;

/** End-user-safe wording for an item the vendor storefront no longer carries. */
export const SELF_SERVICE_UNAVAILABLE_MESSAGE =
  "This app is not currently available. Ask your administrator for help.";

/** The administrator-owned portal configuration. */
export const SelfServiceSettings = Schema.Struct({
  /** When false the portal renders a tidy "not enabled" state for members. */
  enabled: Schema.Boolean,
  /** Markdown-free introductory copy; kept short and shown above the catalogue. */
  intro: Schema.optional(NullableString),
  /** Where a member asks for help with an unavailable item. */
  supportUrl: Schema.optional(NullableString),
  links: Schema.Array(SelfServiceLink),
  updatedAt: Schema.optional(NullableString),
});

export type SelfServiceSettings = typeof SelfServiceSettings.Type;

export const PatchSelfServiceSettingsRequest = Schema.Struct({
  enabled: Schema.optional(Schema.Boolean),
  intro: Schema.optional(NullableString),
  supportUrl: Schema.optional(NullableString),
  links: Schema.optional(Schema.Array(SelfServiceLink)),
});

export type PatchSelfServiceSettingsRequest = typeof PatchSelfServiceSettingsRequest.Type;

/** Publish or unpublish one catalogue item without touching its assignments. */
export const PatchSelfServiceItemRequest = Schema.Struct({
  selfService: Schema.Boolean,
  category: Schema.optional(NullableString),
});

export type PatchSelfServiceItemRequest = typeof PatchSelfServiceItemRequest.Type;

/** One device linked to the signed-in member through the directory. */
export const SelfServiceDevice = Schema.Struct({
  id: DeviceId.schema,
  name: Schema.String,
  proto: DeviceProtocol,
  status: DeviceStatus,
  lastSeenAt: Schema.String,
  /** Catalogue application ids this device reports installed. */
  installedApplicationIds: Schema.Array(ApplicationId.schema),
});

export type SelfServiceDevice = typeof SelfServiceDevice.Type;

/** One published application, reduced to what an end user may know. */
export const SelfServiceApplication = Schema.Struct({
  id: ApplicationId.schema,
  name: Schema.String,
  description: Schema.optional(NullableString),
  category: Schema.String,
  platform: ApplicationPlatform,
  version: Schema.optional(NullableString),
  /** Devices whose inventory reports this app already installed. */
  installedDeviceIds: Schema.Array(DeviceId.schema),
  /**
   * Devices with a queued install that has not been reported as installed yet.
   * Kept separate from `installedDeviceIds` so the portal never claims success
   * at queue time.
   */
  pendingDeviceIds: Schema.Array(DeviceId.schema),
  /** Devices belonging to the caller this app can be installed on. */
  eligibleDeviceIds: Schema.Array(DeviceId.schema),
  /**
   * Present when the app cannot be installed on any of the caller's devices,
   * in end-user wording. The item is still shown so the member can ask for help.
   */
  unavailableReason: Schema.optional(NullableString),
});

export type SelfServiceApplication = typeof SelfServiceApplication.Type;

/** One published script, reduced to what an end user may know. */
export const SelfServiceScript = Schema.Struct({
  id: ScriptId.schema,
  name: Schema.String,
  description: Schema.optional(NullableString),
  category: Schema.String,
  language: ScriptLanguage,
  /** Devices the script's assignments resolve to and that can run scripts. */
  eligibleDeviceIds: Schema.Array(DeviceId.schema),
  /** Last outcome per device, so a repair action shows its history honestly. */
  lastRuns: Schema.Array(
    Schema.Struct({
      deviceId: DeviceId.schema,
      status: Schema.String,
      at: Schema.String,
    }),
  ),
  unavailableReason: Schema.optional(NullableString),
});

export type SelfServiceScript = typeof SelfServiceScript.Type;

/**
 * Platform capability notes shown in the portal. Mattrax never pretends an
 * action exists where the management channel has no command for it.
 */
export const SelfServiceCapability = Schema.Struct({
  proto: DeviceProtocol,
  applicationInstall: Schema.Boolean,
  scriptRun: Schema.Boolean,
  note: Schema.optional(NullableString),
});

export type SelfServiceCapability = typeof SelfServiceCapability.Type;

export const SELF_SERVICE_CAPABILITIES: ReadonlyArray<SelfServiceCapability> = [
  {
    proto: "apple",
    applicationInstall: true,
    scriptRun: true,
    note: "Supervised Macs, iPhones and iPads can install approved apps and run allowed scripts. Apple User Enrollment (BYOD) cannot install managed apps.",
  },
  {
    proto: "win",
    applicationInstall: true,
    scriptRun: true,
    note: "Windows installs need an MSI package and run through OMA-DM; Store-only apps are unavailable.",
  },
  {
    proto: "android",
    applicationInstall: true,
    scriptRun: false,
    note: "Android apps install through the device's managed Google Play policy. Arbitrary scripts are not supported.",
  },
];

/** Everything the portal page needs in one response. */
export const SelfServicePortalResponse = Schema.Struct({
  enabled: Schema.Boolean,
  settings: SelfServiceSettings,
  devices: Schema.Array(SelfServiceDevice),
  applications: Schema.Array(SelfServiceApplication),
  scripts: Schema.Array(SelfServiceScript),
  capabilities: Schema.Array(SelfServiceCapability),
});

export type SelfServicePortalResponse = typeof SelfServicePortalResponse.Type;

/** One catalogue row for the administrator configuration page. */
export const SelfServiceAdminItem = Schema.Struct({
  id: Schema.String,
  kind: Schema.Literals(["application", "script"]),
  name: Schema.String,
  platform: Schema.optional(NullableString),
  /** Current publish state. */
  selfService: Schema.Boolean,
  category: Schema.optional(NullableString),
  /** Devices in this tenant the item currently resolves to. */
  assignedDeviceCount: Schema.Number,
  /** False when the tenant-wide feature the item needs is switched off. */
  eligible: Schema.Boolean,
  reason: Schema.optional(NullableString),
});

export type SelfServiceAdminItem = typeof SelfServiceAdminItem.Type;

export const SelfServiceAdminResponse = Schema.Struct({
  settings: SelfServiceSettings,
  items: Schema.Array(SelfServiceAdminItem),
});

export type SelfServiceAdminResponse = typeof SelfServiceAdminResponse.Type;

export const SelfServiceInstallRequest = Schema.Struct({
  deviceId: DeviceId.schema,
});

export type SelfServiceInstallRequest = typeof SelfServiceInstallRequest.Type;

/**
 * The end-user portal's access state for the signed-in account.
 *
 * The route is authenticated by the ordinary session but does not require
 * tenant membership: the account is resolved to one directory person by the
 * API. These states are deliberately coarse so a page cannot reveal whether an
 * address exists in a tenant it cannot enter.
 */
export const SelfServiceEntryState = Schema.Literals(["ok", "not_enabled", "unavailable"]);

export type SelfServiceEntryState = typeof SelfServiceEntryState.Type;

/**
 * Everything the first-class end-user route renders.
 *
 * When the tenant switch is off the page shows "not enabled"; when the account
 * has no unambiguous directory person it shows "unavailable" and no catalogue.
 * A disabled or removed directory person is reported the same way as someone
 * who was never in the directory, so the page cannot be used to probe state.
 */
export const SelfServiceEntryResponse = Schema.Struct({
  state: SelfServiceEntryState,
  tenantName: Schema.String,
  tenantSlug: Schema.String,
  settings: SelfServiceSettings,
  devices: Schema.Array(SelfServiceDevice),
  applications: Schema.Array(SelfServiceApplication),
  scripts: Schema.Array(SelfServiceScript),
  capabilities: Schema.Array(SelfServiceCapability),
});

export type SelfServiceEntryResponse = typeof SelfServiceEntryResponse.Type;

/**
 * The status of an approval a portal action is waiting on.
 *
 * Scoped to the requesting account by the API, so a directory person can watch
 * their own request without gaining the dashboard approvals queue.
 */
export const SelfServiceEntryApproval = Schema.Struct({
  id: Schema.String,
  action: Schema.String,
  status: Schema.Literals(["pending", "approved", "rejected", "expired", "cancelled"]),
  approvalsRequired: Schema.Number,
  approvalsReceived: Schema.Number,
  expiresAt: Schema.String,
  canRetry: Schema.Boolean,
});

export type SelfServiceEntryApproval = typeof SelfServiceEntryApproval.Type;

/**
 * Whether an account's email may be used as a directory-matching fallback.
 *
 * Only Mattrax's own proof counts. SSO stamps `idp`, invitation/legacy rows
 * stay null, and those accounts resolve through `sso_identity` or nothing.
 */
export const selfServiceEmailFallbackAllowed = (account: {
  readonly emailVerifiedBy: "mattrax" | "idp" | null;
}): boolean => account.emailVerifiedBy === "mattrax";

/** Directory sources that may back a tenant person, strongest first. */
export const SELF_SERVICE_DIRECTORY_SOURCES = ["entra", "scim", "google", "manual"] as const;

export type SelfServiceDirectorySource = (typeof SELF_SERVICE_DIRECTORY_SOURCES)[number];

export type SelfServiceDirectoryCandidate = {
  readonly id: string;
  readonly email: string;
  readonly source: string;
  readonly disabled: boolean;
};

export type SelfServiceDirectoryMatch =
  | { readonly kind: "matched"; readonly user: SelfServiceDirectoryCandidate }
  | { readonly kind: "not_found" | "disabled" | "ambiguous" };

const selfServiceSourceRank = (source: string): number => {
  const index = SELF_SERVICE_DIRECTORY_SOURCES.indexOf(source as SelfServiceDirectorySource);

  // An unknown source is never preferred over a source Mattrax understands.
  return index === -1 ? SELF_SERVICE_DIRECTORY_SOURCES.length : index;
};

/**
 * Pick the directory person an account owns in one tenant.
 *
 * Source precedence is deterministic (Entra, then SCIM, then Google, then a
 * manually created row). A tie at the strongest source across *different*
 * people is ambiguous, and the caller must show the support state instead of
 * guessing: returning the wrong person's devices is worse than returning none.
 * A disabled person always resolves to nothing, even when another source also
 * matches.
 */
export const selectSelfServiceDirectoryMatch = (
  rows: ReadonlyArray<SelfServiceDirectoryCandidate>,
): SelfServiceDirectoryMatch => {
  if (rows.length === 0) return { kind: "not_found" };

  const ranked = [...rows].sort(
    (left, right) => selfServiceSourceRank(left.source) - selfServiceSourceRank(right.source),
  );
  const bestRank = selfServiceSourceRank(ranked[0]!.source);
  const best = ranked.filter((row) => selfServiceSourceRank(row.source) === bestRank);

  if (new Set(best.map((row) => row.id)).size > 1) return { kind: "ambiguous" };
  if (best.some((row) => row.disabled)) return { kind: "disabled" };

  return { kind: "matched", user: best[0]! };
};

/**
 * Normalise a tenant slug from a portal URL.
 *
 * Slugs are globally unique and published links are case-insensitive in
 * practice, so the API lowercases, trims and rejects characters outside the
 * conservative DNS-safe set before querying. Returning `undefined` keeps an
 * unusable slug out of the database instead of turning it into a broad lookup.
 */
export const normaliseSelfServiceSlug = (value: string | null | undefined): string | undefined => {
  const slug = (value ?? "").trim().toLowerCase();

  if (!slug || slug.length > SELF_SERVICE_SLUG_MAX_LENGTH) return undefined;
  if (!/^[a-z0-9](?:[a-z0-9-]*[a-z0-9])?$/.test(slug)) return undefined;

  return slug;
};

/** Normalise an operator-entered category; blank becomes the default bucket. */
export const normaliseSelfServiceCategory = (value: string | null | undefined): string => {
  const trimmed = (value ?? "").trim().replaceAll(/\s+/g, " ");

  return trimmed
    ? trimmed.slice(0, SELF_SERVICE_CATEGORY_MAX_LENGTH)
    : SELF_SERVICE_DEFAULT_CATEGORY;
};

/** Why a bookmark cannot be published, in operator wording. */
export const selfServiceLinkProblem = (link: SelfServiceLink): string | null => {
  const label = link.label.trim();
  const url = link.url.trim();

  if (!label) return "A bookmark needs a label.";
  if (label.length > SELF_SERVICE_TITLE_MAX_LENGTH)
    return `A bookmark label must be at most ${SELF_SERVICE_TITLE_MAX_LENGTH} characters.`;
  if (!url) return "A bookmark needs a URL.";

  let parsed: URL;

  try {
    parsed = new URL(url);
  } catch {
    return "A bookmark URL must be absolute.";
  }

  if (parsed.protocol === "https:") return null;

  // Plain HTTP is only allowed for a loopback development address. Everything
  // a real member follows is HTTPS, so a typo cannot downgrade the link.
  if (
    parsed.protocol === "http:" &&
    (parsed.hostname === "localhost" ||
      parsed.hostname === "127.0.0.1" ||
      parsed.hostname === "[::1]")
  )
    return null;

  return "A bookmark URL must use HTTPS.";
};

/** Why administrator settings cannot be saved, in operator wording. */
export const selfServiceSettingsProblem = (settings: SelfServiceSettings): string | null => {
  if ((settings.intro ?? "").length > SELF_SERVICE_DESCRIPTION_MAX_LENGTH)
    return `The introduction must be at most ${SELF_SERVICE_DESCRIPTION_MAX_LENGTH} characters.`;

  const supportUrl = settings.supportUrl?.trim();

  if (supportUrl) {
    try {
      const parsed = new URL(supportUrl);

      if (parsed.protocol !== "https:" && parsed.protocol !== "mailto:")
        return "The support link must be an HTTPS URL or a mailto: address.";
    } catch {
      return "The support link must be an absolute HTTPS URL or a mailto: address.";
    }
  }

  if (supportUrl && supportUrl.length > SELF_SERVICE_SUPPORT_URL_MAX_LENGTH)
    return `The support link must be at most ${SELF_SERVICE_SUPPORT_URL_MAX_LENGTH} characters.`;

  if (settings.links.length > SELF_SERVICE_LINK_MAX)
    return `At most ${SELF_SERVICE_LINK_MAX} bookmarks can be published.`;

  const seen = new Set<string>();

  for (const link of settings.links) {
    const id = link.id.trim();

    if (!id) return "A bookmark is missing its id.";
    if (seen.has(id)) return "A bookmark can only appear once.";

    seen.add(id);

    const problem = selfServiceLinkProblem(link);

    if (problem) return problem;
    if (link.url.trim().length > SELF_SERVICE_URL_MAX_LENGTH)
      return `A bookmark URL must be at most ${SELF_SERVICE_URL_MAX_LENGTH} characters.`;
    if ((link.description ?? "").length > SELF_SERVICE_DESCRIPTION_MAX_LENGTH)
      return `A bookmark description must be at most ${SELF_SERVICE_DESCRIPTION_MAX_LENGTH} characters.`;
  }

  return null;
};

/** The empty settings a tenant starts with. */
export const emptySelfServiceSettings = (): SelfServiceSettings => ({
  enabled: false,
  intro: null,
  supportUrl: null,
  links: [],
});

/**
 * Whether an item can be published at all.
 *
 * Publishing never widens scope: an item with no assignments is available to
 * nobody. The portal only combines this with the caller's own devices.
 */
export type SelfServicePublishState = {
  readonly eligible: boolean;
  readonly reason?: string;
};

export const selfServiceItemPublishable = (input: {
  readonly selfService: boolean;
  readonly assignedDeviceCount: number;
  readonly featureEnabled: boolean;
}): SelfServicePublishState => {
  if (!input.featureEnabled)
    return { eligible: false, reason: "Self Service is disabled for this tenant." };

  if (input.assignedDeviceCount === 0)
    return {
      eligible: false,
      reason: "Assign this item to a group or device before publishing it.",
    };

  return { eligible: true };
};

/** A stable grouping order that puts uncategorised items last. */
export const selfServiceCategoryOrder = (
  categories: ReadonlyArray<string>,
): ReadonlyArray<string> => {
  const unique = [...new Set(categories)];
  const named = unique.filter((category) => category !== SELF_SERVICE_DEFAULT_CATEGORY).sort();

  return unique.includes(SELF_SERVICE_DEFAULT_CATEGORY)
    ? [...named, SELF_SERVICE_DEFAULT_CATEGORY]
    : named;
};
