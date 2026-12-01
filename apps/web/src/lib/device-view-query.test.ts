import { describe, expect, it } from "vitest";
import { DEVICE_SEARCH_MAX_OFFSET } from "@mattrax/enterprise-domain/client";
import {
  DEVICE_LIST_DEFAULT_PAGE_SIZE,
  deviceFilterConditions,
  deviceSearchQueryFromParams,
  staleDaysValue,
} from "./device-view-query";

const filterState = {
  status: "",
  proto: "",
  groupId: "",
  health: "",
  push: "",
  lostMode: "",
  localAccount: "",
  setup: "",
  notSeenSince: "",
  activation: "",
  staleDays: "",
  attributeKey: "",
  attributeValue: "",
};

describe("device view filters", () => {
  it("shows setup and notSeenSince as FilterBar chips so they survive edits", () => {
    expect(
      deviceFilterConditions({
        ...filterState,
        setup: "awaiting",
        notSeenSince: "2026-01-01T00:00:00.000Z",
      }),
    ).toEqual([
      { field: "setup", operator: "is", values: ["awaiting"] },
      {
        field: "notSeenSince",
        operator: "is",
        values: ["2026-01-01T00:00:00.000Z"],
      },
    ]);
  });
});

describe("device search preload key", () => {
  it("matches the default device table request", () => {
    expect(deviceSearchQueryFromParams({})).toEqual({
      q: undefined,
      match: "substring",
      query: undefined,
      status: undefined,
      proto: undefined,
      groupId: undefined,
      staleDays: undefined,
      health: undefined,
      push: undefined,
      lostMode: undefined,
      localAccount: undefined,
      setup: undefined,
      notSeenSince: undefined,
      activation: undefined,
      attributes: undefined,
      sort: "name",
      direction: "asc",
      limit: DEVICE_LIST_DEFAULT_PAGE_SIZE,
      offset: 0,
    });
  });

  it("defaults to substring matching and honours an explicit prefix link", () => {
    expect(deviceSearchQueryFromParams({ q: "mac" }).match).toBe("substring");
    expect(deviceSearchQueryFromParams({ q: "mac", match: "substring" }).match).toBe("substring");
    expect(deviceSearchQueryFromParams({ q: "mac", match: "prefix" }).match).toBe("prefix");
  });

  it("keeps the filters and paging a deep link carries", () => {
    expect(
      deviceSearchQueryFromParams({
        q: "alice",
        health: "missing",
        groupId: "group-1",
        staleDays: "30",
        attributeKey: "cost_centre",
        attributeValue: "EMEA",
        page: "3",
        pageSize: "25",
        sort: "lastSeenAt",
        direction: "desc",
      }),
    ).toMatchObject({
      q: "alice",
      health: "missing",
      groupId: "group-1",
      staleDays: 30,
      attributes: '{"cost_centre":"EMEA"}',
      sort: "lastSeenAt",
      direction: "desc",
      limit: 25,
      offset: 50,
    });
  });

  it("ignores presentation-only parameters that do not change the query", () => {
    const key = deviceSearchQueryFromParams({
      columns: "name,status",
      view: "my-view",
      import: "1",
    });

    expect(key).not.toHaveProperty("columns");
    expect(key).not.toHaveProperty("view");
    expect(key).not.toHaveProperty("import");
    expect(key.limit).toBe(DEVICE_LIST_DEFAULT_PAGE_SIZE);
    expect(key.offset).toBe(0);
  });

  it("clamps a deep-linked page to the API offset ceiling", () => {
    expect(deviceSearchQueryFromParams({ page: "100000", pageSize: "50" })).toMatchObject({
      limit: 50,
      offset: DEVICE_SEARCH_MAX_OFFSET,
    });
  });

  it("falls back to the first page when paging values are out of range", () => {
    expect(deviceSearchQueryFromParams({ page: "0", pageSize: "999" })).toMatchObject({
      limit: DEVICE_LIST_DEFAULT_PAGE_SIZE,
      offset: 0,
    });
  });

  it("drops empty group and timestamp filters instead of warming a dead key", () => {
    expect(
      deviceSearchQueryFromParams({ groupId: "", notSeenSince: "" }),
    ).toMatchObject({
      groupId: undefined,
      notSeenSince: undefined,
    });
  });
});

describe("stale days", () => {
  it("accepts arbitrary representative days and rejects junk", () => {
    expect(staleDaysValue("13")).toBe("13");
    expect(staleDaysValue("7")).toBe("7");
    expect(staleDaysValue("0")).toBeUndefined();
    expect(staleDaysValue("2.5")).toBeUndefined();
    expect(staleDaysValue("days")).toBeUndefined();
  });
});
