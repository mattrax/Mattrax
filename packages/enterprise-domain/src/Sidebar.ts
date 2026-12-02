import { Schema } from "effect";
import { DashboardIconPreset } from "./dashboard.js";

/** Pinned sidebar entries are section ids or dashboard ids with a prefix. */
export const SIDEBAR_SECTION_PREFIX = "section:";
export const SIDEBAR_DASHBOARD_PREFIX = "dashboard:";

/**
 * The built-in tenant sections that can appear in the rail, in rail order.
 * `app-shell.test.ts` checks that `navFor` renders exactly these; Settings is
 * not part of the scrollable rail and cannot be reordered.
 */
export const SIDEBAR_SECTION_IDS = [
  "overview",
  "dashboards",
  "devices",
  "users",
  "groups",
  "policies",
  "applications",
  "patch-management",
  "scripts",
  "self-service",
  "restricted-software",
  "security",
] as const;

export type SidebarSectionId = (typeof SIDEBAR_SECTION_IDS)[number];

const knownSectionIds = new Set<string>(SIDEBAR_SECTION_IDS);

/** Enough room for every section plus a long pinned rail, without abuse. */
export const SIDEBAR_PREFERENCE_MAX_ITEMS = 100;
export const SIDEBAR_TOKEN_MAX_LENGTH = 80;

const SidebarToken = Schema.String.pipe(
  Schema.check(Schema.isMinLength(1)),
  Schema.check(Schema.isMaxLength(SIDEBAR_TOKEN_MAX_LENGTH)),
);

/** A member's personal rail order and pinned entries for one tenant. */
export const SidebarPreference = Schema.Struct({
  order: Schema.Array(SidebarToken).check(Schema.isMaxLength(SIDEBAR_PREFERENCE_MAX_ITEMS)),
  pinned: Schema.Array(SidebarToken).check(Schema.isMaxLength(SIDEBAR_PREFERENCE_MAX_ITEMS)),
});

export type SidebarPreference = typeof SidebarPreference.Type;

/** The name and artwork the rail can paint before the dashboards list loads. */
export const SidebarPinnedDashboard = Schema.Struct({
  id: Schema.String,
  name: Schema.String,
  icon: Schema.optional(Schema.NullOr(DashboardIconPreset)),
  iconUrl: Schema.optional(Schema.NullOr(Schema.String)),
});

export type SidebarPinnedDashboard = typeof SidebarPinnedDashboard.Type;

export const SidebarPreferenceResponse = Schema.Struct({
  preference: SidebarPreference,
  /** Pinned dashboards in the same order as the preference tokens. */
  dashboards: Schema.Array(SidebarPinnedDashboard),
});

export type SidebarPreferenceResponse = typeof SidebarPreferenceResponse.Type;

export const emptySidebarPreference = (): SidebarPreference => ({ order: [], pinned: [] });

export const isSidebarSectionToken = (value: string): boolean =>
  /^section:[A-Za-z0-9_-]+$/.test(value);

export const isSidebarDashboardToken = (value: string): boolean =>
  value.startsWith(SIDEBAR_DASHBOARD_PREFIX) && /^dashboard:[A-Za-z0-9_-]+$/.test(value);

export const isKnownSidebarSectionId = (value: string): value is SidebarSectionId =>
  knownSectionIds.has(value);

export const isKnownSidebarSectionToken = (value: string): boolean =>
  isSidebarSectionToken(value) &&
  isKnownSidebarSectionId(value.slice(SIDEBAR_SECTION_PREFIX.length));

/**
 * Why stored rail state is malformed, or null when it is safe to save.
 *
 * `order` carries bare section ids; `pinned` carries prefixed section or
 * dashboard tokens. Comparing the two therefore normalises the order entry.
 */
export const sidebarPreferenceProblem = (preference: SidebarPreference): string | null => {
  const seen = new Set<string>();

  for (const id of preference.order) {
    if (!isKnownSidebarSectionId(id)) return "Sidebar order must name a known section.";

    const token = `${SIDEBAR_SECTION_PREFIX}${id}`;

    if (seen.has(token)) return "A sidebar entry can only appear once.";
    seen.add(token);
  }

  for (const token of preference.pinned) {
    if (!isKnownSidebarSectionToken(token) && !isSidebarDashboardToken(token))
      return "Pinned entries must name a known section or dashboard.";
    if (seen.has(token)) return "A sidebar entry can only appear once.";
    seen.add(token);
  }

  return null;
};

/** Drop entries this deployment no longer understands without widening access. */
export const normalizeSidebarPreference = (preference: SidebarPreference): SidebarPreference => {
  const seen = new Set<string>();
  const order = preference.order.filter(
    (id) =>
      isKnownSidebarSectionId(id) &&
      !seen.has(`${SIDEBAR_SECTION_PREFIX}${id}`) &&
      seen.add(`${SIDEBAR_SECTION_PREFIX}${id}`),
  );
  const pinned = preference.pinned.filter((token) => {
    if (!isKnownSidebarSectionToken(token) && !isSidebarDashboardToken(token)) return false;
    if (seen.has(token)) return false;
    seen.add(token);

    return true;
  });

  return { order: [...order], pinned: [...pinned] };
};
