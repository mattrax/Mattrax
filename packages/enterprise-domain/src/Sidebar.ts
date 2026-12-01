import { Schema } from "effect";
import { DashboardIconPreset } from "./dashboard.js";

/** Pinned sidebar entries are section ids or dashboard ids with a prefix. */
export const SIDEBAR_SECTION_PREFIX = "section:";
export const SIDEBAR_DASHBOARD_PREFIX = "dashboard:";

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

/** Why stored rail state is malformed, or null when it is safe to save. */
export const sidebarPreferenceProblem = (preference: SidebarPreference): string | null => {
  const seen = new Set<string>();

  for (const token of [...preference.order, ...preference.pinned]) {
    if (!isSidebarSectionToken(token) && !isSidebarDashboardToken(token))
      return "Sidebar entries must name a section or dashboard.";
    if (seen.has(token)) return "A sidebar entry can only appear once.";
    seen.add(token);
  }

  return null;
};
