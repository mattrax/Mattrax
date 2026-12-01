import { WidgetId } from "@mattrax/crypto";
import { Schema } from "effect";
import { describe, expect, it } from "vitest";
import {
  CreateDashboardWidgetRequest,
  DashboardPieConfig,
  DashboardStatConfig,
  DashboardTableConfig,
  DashboardWidget,
  WidgetLayout,
  dashboardQueryForWidget,
} from "./dashboard.ts";

const widget = (config: unknown, type: "table" | "pie" | "stat" | "markdown" = "table") => ({
  id: WidgetId.fromParam("wg_widget-1"),
  type,
  title: "Managed devices",
  config,
  x: 0,
  y: 0,
  w: 6,
  h: 4,
  createdAt: "2026-01-01T00:00:00.000Z",
  updatedAt: "2026-01-01T00:00:00.000Z",
});

const decodeWidget = Schema.decodeUnknownSync(DashboardWidget);

describe("dashboard widget config", () => {
  it("decodes the fields each variant writes", () => {
    expect(
      decodeWidget(widget({ dataset: "devices", query: { all: [] }, columns: ["name"], limit: 10 }))
        .config,
    ).toEqual({ dataset: "devices", query: { all: [] }, columns: ["name"], limit: 10 });

    expect(
      Schema.decodeUnknownSync(DashboardTableConfig)({
        dataset: "software",
        query: { all: [] },
        columns: ["name"],
      }),
    ).toEqual({ dataset: "software", query: { all: [] }, columns: ["name"] });

    expect(
      Schema.decodeUnknownSync(DashboardPieConfig)({
        dataset: "users",
        query: { all: [] },
        dimension: "status",
      }).dimension,
    ).toBe("status");

    expect(
      Schema.decodeUnknownSync(DashboardStatConfig)({ dataset: "devices", query: { all: [] } })
        .dataset,
    ).toBe("devices");

    expect(
      Schema.decodeUnknownSync(DashboardTableConfig)({
        dataset: "usage",
        query: { all: [] },
        licenceStatus: "over-allocated",
      }),
    ).toEqual({
      dataset: "usage",
      query: { all: [] },
      licenceStatus: "over-allocated",
    });
  });

  it("rejects an unknown dataset instead of storing it as unknown JSON", () => {
    expect(() => decodeWidget(widget({ dataset: "policies", query: { all: [] } }))).toThrow();
    expect(() =>
      Schema.decodeUnknownSync(CreateDashboardWidgetRequest)({
        type: "table",
        title: "Devices",
        config: { dataset: "policies", query: { all: [] } },
      }),
    ).toThrow();
  });

  it("rejects a config field of the wrong type", () => {
    expect(() =>
      decodeWidget(widget({ dataset: "devices", query: { all: [] }, columns: "name" })),
    ).toThrow();
  });

  it("shares one grid cell schema with the client", () => {
    expect(
      Schema.decodeUnknownSync(WidgetLayout)({ x: 1, y: 2, w: 3, h: 4 }),
    ).toEqual({ x: 1, y: 2, w: 3, h: 4 });
    expect(() =>
      Schema.decodeUnknownSync(WidgetLayout)({ x: 1, y: 2, w: 3, h: "4" }),
    ).toThrow();
  });
});

describe("dashboardQueryForWidget", () => {
  it("reads the directory filter the backend now preserves", () => {
    expect(
      dashboardQueryForWidget({
        type: "table",
        config: { dataset: "users", userFilter: { status: "disabled" }, columns: ["name"] },
      }),
    ).toEqual({
      dataset: "users",
      query: { all: [] },
      userFilter: { status: "disabled" },
      groupBy: undefined,
      limit: undefined,
      countOnly: false,
    });
  });

  it("carries the usage licence filter only when one is set", () => {
    expect(
      dashboardQueryForWidget({
        type: "table",
        config: { dataset: "usage", licenceStatus: "unused", columns: ["name"] },
      }),
    ).toEqual({
      dataset: "usage",
      query: { all: [] },
      licenceStatus: "unused",
      groupBy: undefined,
      limit: undefined,
      countOnly: false,
    });

    expect(
      "licenceStatus" in
        dashboardQueryForWidget({
          type: "table",
          config: { dataset: "usage", columns: ["name"] },
        }),
    ).toBe(false);
  });

  it("passes the pie dimension as the bucket group", () => {
    expect(
      dashboardQueryForWidget({
        type: "pie",
        config: { dataset: "devices", query: { all: [] }, dimension: "platform" },
      }).groupBy,
    ).toBe("platform");
  });
});
