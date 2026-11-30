import { DashboardId } from "@mattrax/crypto";
import { describe, expect, it } from "vitest";
import type { DashboardSummary } from "@mattrax/enterprise-domain/client";
import { overviewListState, overviewSummary } from "./overview-state";

const summary = (
  overrides: Partial<Omit<DashboardSummary, "id">> & { id?: string } = {},
): DashboardSummary => {
  const { id = "dashboard-1", ...rest } = overrides;

  return {
    id: DashboardId.fromParam(id),
    name: "Overview",
    description: null,
    isDefault: false,
    widgetCount: 0,
    createdAt: "2026-01-01T00:00:00.000Z",
    updatedAt: "2026-01-01T00:00:00.000Z",
    ...rest,
  };
};

describe("overview list state", () => {
  it("stays pending while the dashboards query is in flight", () => {
    expect(overviewListState({ data: undefined, isPending: true, error: undefined })).toBe(
      "pending",
    );
  });

  it("does not fall back to the preview on a failed query", () => {
    expect(
      overviewListState({ data: undefined, isPending: false, error: new Error("offline") }),
    ).toBe("error");
  });

  it("keeps stale data visible when a refetch fails", () => {
    expect(
      overviewListState({
        data: { dashboards: [summary()] },
        isPending: false,
        error: new Error("offline"),
      }),
    ).toBe("ready");
  });

  it("only previews a settled list that has no dashboards", () => {
    expect(overviewListState({ data: { dashboards: [] }, isPending: false, error: undefined })).toBe(
      "empty",
    );
  });

  it("is ready once the list has a dashboard", () => {
    expect(
      overviewListState({
        data: { dashboards: [summary()] },
        isPending: false,
        error: undefined,
      }),
    ).toBe("ready");
  });
});

describe("overview summary selection", () => {
  it("prefers the default dashboard over the first in the list", () => {
    const custom = summary({ id: "custom", name: "Custom" });
    const fallback = summary({ id: "default", name: "Default", isDefault: true });

    expect(overviewSummary([custom, fallback])?.id).toBe(DashboardId.fromParam("default"));
  });

  it("uses the first dashboard when none is the default", () => {
    const first = summary({ id: "first" });
    const second = summary({ id: "second" });

    expect(overviewSummary([first, second])?.id).toBe(DashboardId.fromParam("first"));
  });

  it("returns undefined for an empty list", () => {
    expect(overviewSummary([])).toBeUndefined();
  });
});
