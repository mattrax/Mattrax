/**
 * Presentation helpers for the first-class end-user Self Service route.
 *
 * The API deliberately collapses every identity failure into one "unavailable"
 * state, so the page needs exactly three honest states. Keeping the copy and
 * URL construction here makes them testable without rendering the route.
 */

/** The published URL a tenant hands to its people. */
export const selfServiceEntryPath = (tenantSlug: string): string =>
  `/self-service/${encodeURIComponent(tenantSlug)}`;

/** Where a signed-out visitor returns after signing in. */
export const selfServiceSignInHref = (tenantSlug: string): string =>
  `/login?returnTo=${encodeURIComponent(selfServiceEntryPath(tenantSlug))}`;

export type SelfServiceEntryViewState = "ok" | "not_enabled" | "unavailable";

export type SelfServiceEntryCopy = {
  readonly title: string;
  readonly description: string;
};

/**
 * Copy for the two states that replace the catalogue. "unavailable" is shared
 * by non-members, disabled people and ambiguous directory matches so the page
 * cannot be used to probe another tenant's directory.
 */
export const selfServiceEntryCopy = (state: SelfServiceEntryViewState): SelfServiceEntryCopy => {
  switch (state) {
    case "not_enabled":
      return {
        title: "Self Service is not switched on",
        description:
          "Your administrator has not enabled Self Service for this organisation yet. Contact them if you need software installed.",
      };
    case "unavailable":
      return {
        title: "Self Service is not available to you",
        description:
          "Your account is not linked to a person in this organisation's directory. Ask your administrator to check your access.",
      };
    case "ok":
      return {
        title: "Self Service",
        description:
          "Install software your administrator has approved, and run the repair actions available for your devices.",
      };
  }
};

/** Platform label kept identical to the administrator surface. */
export const selfServicePlatformLabel = (proto: string): string =>
  proto === "apple" ? "Apple" : proto === "win" ? "Windows" : "Android";
