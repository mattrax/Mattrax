import { describe, expect, it } from "vitest";
import {
  emptySidebarPreference,
  isSidebarDashboardToken,
  isSidebarSectionToken,
  normalizeSidebarPreference,
  SIDEBAR_SECTION_IDS,
  sidebarPreferenceProblem,
} from "./Sidebar.ts";

describe("sidebar preference validation", () => {
  it("accepts the real payload shape: bare section order and prefixed pins", () => {
    expect(emptySidebarPreference()).toEqual({ order: [], pinned: [] });
    expect(
      sidebarPreferenceProblem({
        order: ["overview", "devices"],
        pinned: ["section:policies", "dashboard:dash_1"],
      }),
    ).toBeNull();
  });

  it("rejects order entries that are not known section ids", () => {
    expect(sidebarPreferenceProblem({ order: ["section:overview"], pinned: [] })).toMatch(
      /known section/,
    );
    expect(sidebarPreferenceProblem({ order: ["missing"], pinned: [] })).toMatch(/known section/);
    expect(sidebarPreferenceProblem({ order: ["dashboard:dash_1"], pinned: [] })).toMatch(
      /known section/,
    );
  });

  it("rejects malformed and unknown pinned entries", () => {
    expect(sidebarPreferenceProblem({ order: [], pinned: ["section:../../etc"] })).toMatch(
      /known section or dashboard/,
    );
    expect(sidebarPreferenceProblem({ order: [], pinned: ["section:missing"] })).toMatch(
      /known section or dashboard/,
    );
    expect(sidebarPreferenceProblem({ order: [], pinned: ["dashboard:"] })).toMatch(
      /known section or dashboard/,
    );
  });

  it("rejects duplicates across the main and pinned lists", () => {
    expect(
      sidebarPreferenceProblem({
        order: ["devices"],
        pinned: ["section:devices"],
      }),
    ).toMatch(/only appear once/);
  });

  it("normalises stored rows without inventing entries", () => {
    expect(
      normalizeSidebarPreference({
        order: ["missing", "devices", "devices", "dashboard:dash_1"],
        pinned: ["section:missing", "section:policies", "section:policies", "dashboard:dash_1"],
      }),
    ).toEqual({ order: ["devices"], pinned: ["section:policies", "dashboard:dash_1"] });
  });

  it("keeps the canonical section list in the order the rail renders", () => {
    expect(SIDEBAR_SECTION_IDS).toEqual([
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
    ]);
  });

  it("classifies each token kind", () => {
    expect(isSidebarSectionToken("section:devices")).toBe(true);
    expect(isSidebarSectionToken("dashboard:dash_1")).toBe(false);
    expect(isSidebarDashboardToken("dashboard:dash_1")).toBe(true);
    expect(isSidebarDashboardToken("section:devices")).toBe(false);
  });
});
