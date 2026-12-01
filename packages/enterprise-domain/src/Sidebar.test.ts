import { describe, expect, it } from "vitest";
import {
  emptySidebarPreference,
  isSidebarDashboardToken,
  isSidebarSectionToken,
  sidebarPreferenceProblem,
} from "./Sidebar.ts";

describe("sidebar preference validation", () => {
  it("accepts section and dashboard tokens", () => {
    expect(emptySidebarPreference()).toEqual({ order: [], pinned: [] });
    expect(
      sidebarPreferenceProblem({
        order: ["section:overview", "section:devices"],
        pinned: ["section:policies", "dashboard:dash_1"],
      }),
    ).toBeNull();
  });

  it("rejects unknown prefixes and malformed ids", () => {
    expect(sidebarPreferenceProblem({ order: ["devices"], pinned: [] })).toMatch(
      /section or dashboard/,
    );
    expect(sidebarPreferenceProblem({ order: ["section:../../etc"], pinned: [] })).toMatch(
      /section or dashboard/,
    );
    expect(sidebarPreferenceProblem({ order: [], pinned: ["dashboard:"] })).toMatch(
      /section or dashboard/,
    );
  });

  it("rejects duplicates across the main and pinned lists", () => {
    expect(
      sidebarPreferenceProblem({
        order: ["section:devices"],
        pinned: ["section:devices"],
      }),
    ).toMatch(/only appear once/);
  });

  it("classifies each token kind", () => {
    expect(isSidebarSectionToken("section:devices")).toBe(true);
    expect(isSidebarSectionToken("dashboard:dash_1")).toBe(false);
    expect(isSidebarDashboardToken("dashboard:dash_1")).toBe(true);
    expect(isSidebarDashboardToken("section:devices")).toBe(false);
  });
});
