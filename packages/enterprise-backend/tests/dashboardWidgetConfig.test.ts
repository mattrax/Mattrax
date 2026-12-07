import { describe, expect, it } from "vitest";
import { normalizeWidgetConfig } from "../src/Policy/dashboardQuery.ts";

describe("normalizeWidgetConfig", () => {
  it("keeps the users dataset and its directory filter", () => {
    expect(
      normalizeWidgetConfig("table", {
        dataset: "users",
        query: { all: [] },
        userFilter: { status: "disabled" },
        columns: ["name", "email"],
      }),
    ).toEqual({
      dataset: "users",
      query: { all: [] },
      userFilter: { status: "disabled" },
      columns: ["name", "email"],
    });
  });

  it("keeps the directory filter on a users stat", () => {
    expect(
      normalizeWidgetConfig("stat", {
        dataset: "users",
        query: { all: [] },
        userFilter: { status: "active" },
      }),
    ).toEqual({
      dataset: "users",
      query: { all: [] },
      userFilter: { status: "active" },
    });
  });

  it("keeps the directory filter on a users pie", () => {
    expect(
      normalizeWidgetConfig("pie", {
        dataset: "users",
        query: { all: [] },
        userFilter: { source: "entra" },
        dimension: "status",
      }),
    ).toEqual({
      dataset: "users",
      query: { all: [] },
      userFilter: { source: "entra" },
      dimension: "status",
    });
  });

  it("keeps an optional breakdown on a count", () => {
    expect(
      normalizeWidgetConfig("stat", {
        dataset: "devices",
        query: { all: [] },
        label: "Devices",
        dimension: "platform",
      }),
    ).toEqual({
      dataset: "devices",
      query: { all: [] },
      label: "Devices",
      dimension: "platform",
    });
  });

  it("normalises a bar chart like every other bucketed chart", () => {
    expect(
      normalizeWidgetConfig("bar", {
        dataset: "devices",
        query: { all: [] },
        dimension: "platform",
      }),
    ).toEqual({
      dataset: "devices",
      query: { all: [] },
      dimension: "platform",
    });

    expect(() => normalizeWidgetConfig("bar", { dataset: "devices", query: { all: [] } })).toThrow(
      /Dimension is required/,
    );
  });

  it("drops fields the widget type does not read", () => {
    expect(
      normalizeWidgetConfig("stat", {
        dataset: "devices",
        query: { all: [] },
        columns: ["name"],
        label: "  Devices  ",
      }),
    ).toEqual({ dataset: "devices", query: { all: [] }, label: "Devices" });
  });

  it("still rejects a dataset outside the contract", () => {
    expect(() =>
      normalizeWidgetConfig("stat", { dataset: "policies", query: { all: [] } }),
    ).toThrow(/Choose a devices, software, users or usage dataset/);
  });
});
