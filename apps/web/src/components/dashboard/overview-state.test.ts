import { DashboardId } from "@mattrax/crypto";
import { describe, expect, it } from "vitest";
import type { Dashboard, TenantOverviewResponse } from "@mattrax/enterprise-domain/client";
import { overviewState } from "./overview-state";

const dashboard = (): Dashboard => ({
  id: DashboardId.fromParam("dashboard-1"),
  name: "Overview",
  description: null,
  isDefault: true,
  widgetCount: 0,
  widgets: [],
  createdAt: "2026-01-01T00:00:00.000Z",
  updatedAt: "2026-01-01T00:00:00.000Z",
});

const response = (value: Dashboard | null): TenantOverviewResponse => ({
  health: null,
  dashboard: value,
  widgets: { results: [] },
});

describe("overview response state", () => {
  it("stays pending while the overview request is in flight", () => {
    expect(overviewState({ data: undefined, isPending: true, error: undefined })).toBe("pending");
  });

  it("does not fall back to the preview on a failed request", () => {
    expect(
      overviewState({ data: undefined, isPending: false, error: new Error("offline") }),
    ).toBe("error");
  });

  it("keeps the dashboard visible when a refetch fails", () => {
    expect(
      overviewState({
        data: response(dashboard()),
        isPending: false,
        error: new Error("offline"),
      }),
    ).toBe("ready");
  });

  it("only previews a settled response with no dashboard", () => {
    expect(overviewState({ data: response(null), isPending: false, error: undefined })).toBe(
      "empty",
    );
  });

  it("is ready once the response carries a dashboard", () => {
    expect(
      overviewState({ data: response(dashboard()), isPending: false, error: undefined }),
    ).toBe("ready");
  });
});
