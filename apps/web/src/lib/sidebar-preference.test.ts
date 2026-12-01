import { describe, expect, it } from "vitest";
import {
  applySidebarDrag,
  dashboardIdFromToken,
  isSidebarDashboardToken,
  resolveSidebarLayout,
  sectionIdFromToken,
  sidebarDashboardToken,
  sidebarSectionToken,
} from "./sidebar-preference";

const defaults = ["overview", "dashboards", "devices", "users", "groups"];

describe("resolveSidebarLayout", () => {
  it("keeps the default order when no preference is stored", () => {
    expect(resolveSidebarLayout(defaults, undefined)).toEqual({
      main: defaults,
      pinned: [],
      pinnedSections: [],
      pinnedDashboards: [],
    });
  });

  it("applies a stored order and appends sections added later", () => {
    const layout = resolveSidebarLayout(defaults, {
      order: ["devices", "overview"],
      pinned: [],
    });

    expect(layout.main).toEqual(["devices", "overview", "dashboards", "users", "groups"]);
  });

  it("moves pinned sections out of the main rail in pinned order", () => {
    const layout = resolveSidebarLayout(defaults, {
      order: ["overview", "dashboards", "devices", "users", "groups"],
      pinned: [sidebarSectionToken("groups"), sidebarDashboardToken("dash_1")],
    });

    expect(layout.main).toEqual(["overview", "dashboards", "devices", "users"]);
    expect(layout.pinned).toEqual(["section:groups", "dashboard:dash_1"]);
    expect(layout.pinnedSections).toEqual(["groups"]);
    expect(layout.pinnedDashboards).toEqual(["dash_1"]);
  });

  it("ignores entries this role cannot see or that no longer exist", () => {
    const layout = resolveSidebarLayout(defaults, {
      order: ["missing", "devices"],
      pinned: [sidebarSectionToken("missing"), "not-a-token"],
    });

    expect(layout.main).toEqual(["devices", "overview", "dashboards", "users", "groups"]);
    expect(layout.pinned).toEqual([]);
  });
});

describe("applySidebarDrag", () => {
  const base = {
    main: ["overview", "devices"],
    pinned: [sidebarSectionToken("policies"), sidebarDashboardToken("dash_1")],
  };

  it("pins a section before another pinned entry", () => {
    expect(
      applySidebarDrag({
        ...base,
        token: sidebarSectionToken("devices"),
        targetGroup: "pinned",
        targetToken: sidebarSectionToken("policies"),
        position: "before",
      }),
    ).toEqual({
      main: ["overview"],
      pinned: [sidebarSectionToken("devices"), ...base.pinned],
    });
  });

  it("unpins a section back into the main rail", () => {
    expect(
      applySidebarDrag({
        ...base,
        token: sidebarSectionToken("policies"),
        targetGroup: "main",
        targetToken: sidebarSectionToken("devices"),
        position: "after",
      }),
    ).toEqual({
      main: ["overview", "devices", "policies"],
      pinned: [sidebarDashboardToken("dash_1")],
    });
  });

  it("removes a dashboard dropped on the main rail", () => {
    expect(
      applySidebarDrag({
        ...base,
        token: sidebarDashboardToken("dash_1"),
        targetGroup: "main",
      }),
    ).toEqual({ main: ["overview", "devices"], pinned: [sidebarSectionToken("policies")] });
  });

  it("reorders pinned entries without touching the main rail", () => {
    expect(
      applySidebarDrag({
        ...base,
        token: sidebarDashboardToken("dash_1"),
        targetGroup: "pinned",
        targetToken: sidebarSectionToken("policies"),
        position: "before",
      }),
    ).toEqual({
      main: base.main,
      pinned: [sidebarDashboardToken("dash_1"), sidebarSectionToken("policies")],
    });
  });

  it("leaves the layout unchanged when a row is dropped on itself", () => {
    expect(
      applySidebarDrag({
        ...base,
        token: sidebarSectionToken("policies"),
        targetGroup: "pinned",
        targetToken: sidebarSectionToken("policies"),
        position: "before",
      }),
    ).toEqual(base);
  });

  it("appends to a group when dropped on its empty space", () => {
    expect(
      applySidebarDrag({
        main: ["overview"],
        pinned: [],
        token: sidebarSectionToken("devices"),
        targetGroup: "pinned",
      }),
    ).toEqual({ main: ["overview"], pinned: [sidebarSectionToken("devices")] });
  });
});

describe("token helpers", () => {
  it("round-trips section and dashboard tokens", () => {
    expect(sectionIdFromToken(sidebarSectionToken("devices"))).toBe("devices");
    expect(dashboardIdFromToken(sidebarDashboardToken("dash_1"))).toBe("dash_1");
    expect(isSidebarDashboardToken(sidebarDashboardToken("dash_1"))).toBe(true);
  });
});
