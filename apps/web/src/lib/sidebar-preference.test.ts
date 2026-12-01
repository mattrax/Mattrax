import { describe, expect, it } from "vitest";
import {
  applySidebarDrag,
  dashboardIdFromToken,
  isSidebarDashboardToken,
  migrateLegacyPinnedDashboards,
  moveSidebarTokenByStep,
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

describe("moveSidebarTokenByStep", () => {
  it("moves main-rail sections up and down", () => {
    expect(
      moveSidebarTokenByStep({
        main: ["overview", "devices", "users"],
        pinned: [],
        token: "section:overview",
        group: "main",
        direction: 1,
      }),
    ).toEqual({ main: ["devices", "overview", "users"], pinned: [] });
    expect(
      moveSidebarTokenByStep({
        main: ["overview", "devices", "users"],
        pinned: [],
        token: "section:users",
        group: "main",
        direction: -1,
      }),
    ).toEqual({ main: ["overview", "users", "devices"], pinned: [] });
  });

  it("moves pinned sections and dashboards in their stored order", () => {
    const pinned = ["section:policies", "dashboard:dash_1"];

    expect(
      moveSidebarTokenByStep({
        main: ["overview"],
        pinned,
        token: "dashboard:dash_1",
        group: "pinned",
        direction: -1,
      }),
    ).toEqual({ main: ["overview"], pinned: ["dashboard:dash_1", "section:policies"] });
  });

  it("is a no-op at either end of a group", () => {
    const input = {
      main: ["overview", "devices"],
      pinned: [],
      token: "section:overview",
      group: "main" as const,
      direction: -1 as const,
    };

    expect(moveSidebarTokenByStep(input)).toEqual({ main: input.main, pinned: [] });
  });
});

describe("legacy pin migration", () => {
  const key = "mattrax:pinned-dashboards";
  const storage = (initial: string) => {
    const values = new Map([[key, initial]]);

    return {
      getItem: (name: string) => values.get(name) ?? null,
      setItem: (name: string, value: string) => void values.set(name, value),
      removeItem: (name: string) => void values.delete(name),
    };
  };

  it("keeps the legacy key until the caller confirms the save", () => {
    const store = storage(
      JSON.stringify([
        { tenantId: "acme", dashboardId: "dash_1", name: "Operations" },
        { tenantId: "acme", dashboardId: "dash_2", name: "Security" },
        { tenantId: "other", dashboardId: "dash_3", name: "Other" },
      ]),
    );
    const migration = migrateLegacyPinnedDashboards(
      "acme",
      { order: ["devices"], pinned: ["section:policies"] },
      store,
    );

    expect(migration).toBeDefined();
    expect(migration?.changed).toBe(true);
    expect(migration?.preference.pinned).toEqual([
      "section:policies",
      "dashboard:dash_1",
      "dashboard:dash_2",
    ]);
    expect(store.getItem(key)).toContain("dash_1");

    migration?.finish();

    expect(JSON.parse(store.getItem(key)!)).toEqual([
      { tenantId: "other", dashboardId: "dash_3", name: "Other" },
    ]);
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
