import { describe, expect, it } from "vitest";
import { getTableSelectionBlocks, pickHoveredRow } from "./table-hover";

const rows = [
  { index: 2, top: 0, bottom: 40 },
  { index: 3, top: 41, bottom: 81 },
  { index: 4, top: 82, bottom: 122 },
];

describe("pickHoveredRow", () => {
  it("picks the row under the pointer", () => {
    expect(pickHoveredRow(rows, 60)?.index).toBe(3);
  });

  it("glides across the one-pixel seam between rows", () => {
    expect(pickHoveredRow(rows, 40.5)?.index).toBe(2);
  });

  it("does not light the header above the first row or the space below the last", () => {
    expect(pickHoveredRow(rows, -4)).toBeNull();
    expect(pickHoveredRow(rows, 130)).toBeNull();
  });

  it("returns nothing for an empty body", () => {
    expect(pickHoveredRow([], 10)).toBeNull();
  });
});

describe("getTableSelectionBlocks", () => {
  const offsets = [0, 40, 80, 120, 160, 200, 240];

  it("merges a contiguous run into one block", () => {
    const blocks = getTableSelectionBlocks({
      rowCount: 6,
      isSelected: (index) => index >= 1 && index <= 3,
      offsets,
      start: 0,
      end: 6,
    });

    expect(blocks).toEqual([
      { key: "1-4", top: 40, height: 120, roundTop: true, roundBottom: true },
    ]);
  });

  it("keeps separate runs apart", () => {
    const blocks = getTableSelectionBlocks({
      rowCount: 6,
      isSelected: (index) => index === 1 || index === 4,
      offsets,
      start: 0,
      end: 6,
    });

    expect(blocks.map((block) => block.key)).toEqual(["1-2", "4-5"]);
  });

  it("clips to the rendered window without rounding a run that continues", () => {
    const blocks = getTableSelectionBlocks({
      rowCount: 6,
      isSelected: (index) => index >= 1 && index <= 4,
      offsets,
      start: 2,
      end: 4,
    });

    expect(blocks).toEqual([
      { key: "1-5", top: 80, height: 80, roundTop: false, roundBottom: false },
    ]);
  });
});
