import { describe, expect, it } from "vitest";
import {
  DEFAULT_VISIBLE_ATTRIBUTE_COLUMNS,
  attributeColumnHiddenByDefault,
  toggleVisibleColumnIds,
} from "./table-columns";

const columns = [{ id: "name" }, { id: "status" }, { id: "serial" }, { id: "model" }];

describe("attribute column defaults", () => {
  it("shows only the first attribute columns until the operator asks for more", () => {
    expect(DEFAULT_VISIBLE_ATTRIBUTE_COLUMNS).toBe(4);

    for (let index = 0; index < DEFAULT_VISIBLE_ATTRIBUTE_COLUMNS; index++)
      expect(attributeColumnHiddenByDefault(index)).toBe(false);

    expect(attributeColumnHiddenByDefault(DEFAULT_VISIBLE_ATTRIBUTE_COLUMNS)).toBe(true);
    expect(attributeColumnHiddenByDefault(DEFAULT_VISIBLE_ATTRIBUTE_COLUMNS + 20)).toBe(true);
  });
});

describe("controlled table columns", () => {
  it("adds one column to the active view's set instead of resetting to defaults", () => {
    expect(toggleVisibleColumnIds(columns, ["name", "model"], "serial", true)).toEqual([
      "name",
      "serial",
      "model",
    ]);
  });

  it("removes only the toggled column and keeps the rest", () => {
    expect(toggleVisibleColumnIds(columns, ["name", "status", "model"], "status", false)).toEqual([
      "name",
      "model",
    ]);
  });

  it("preserves the view's order when re-enabling a middle column", () => {
    expect(toggleVisibleColumnIds(columns, ["name", "model"], "status", true)).toEqual([
      "name",
      "status",
      "model",
    ]);
  });
});
