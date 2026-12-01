import { describe, expect, it } from "vitest";
import { COMPLETE_LIST_MAX_ROWS, collectAllPages, legacyListWindow } from "./complete-list";

const page = <Row>(items: Row[], total: number) => ({ items, total });

describe("complete list collection", () => {
  it("walks every page when the tenant fits under the ceiling", async () => {
    const calls: number[] = [];

    const result = await collectAllPages(async (offset, limit) => {
      calls.push(offset);
      expect(limit).toBe(500);

      return offset === 0 ? page([1, 2], 3) : page([3], 3);
    });

    expect(calls).toEqual([0, 2]);
    expect(result).toMatchObject({ rows: [1, 2, 3], total: 3, complete: true });
  });

  it("reports an incomplete read instead of returning a truncated subset", async () => {
    const row = (index: number) => index;

    const result = await collectAllPages(async (offset) => {
      // A page that never reaches the reported total keeps the walk going
      // until the row ceiling stops it.
      return page(
        Array.from({ length: 500 }, (_, index) => row(offset + index)),
        20_000,
      );
    });

    expect(result.complete).toBe(false);
    expect(result.rows).toHaveLength(COMPLETE_LIST_MAX_ROWS);
  });

  it("names the requested page window, defaulting to the capped page", () => {
    expect(legacyListWindow()).toEqual([500, 0]);
    expect(legacyListWindow({ limit: 100, offset: 200 })).toEqual([100, 200]);
    expect(legacyListWindow({ offset: 0 })).toEqual([500, 0]);
  });
});
