import { describe, expect, it } from "vitest";
import {
  EDGE_SWIPE_INTENT_PX,
  EDGE_SWIPE_START_PX,
  edgeSwipeAxis,
  edgeSwipeOpensSidebar,
  isEdgeSwipeStart,
} from "./edge-swipe";

describe("left-edge swipe", () => {
  it("only starts inside the left-edge strip", () => {
    expect(isEdgeSwipeStart(0)).toBe(true);
    expect(isEdgeSwipeStart(EDGE_SWIPE_START_PX)).toBe(true);
    expect(isEdgeSwipeStart(EDGE_SWIPE_START_PX + 1)).toBe(false);
    expect(isEdgeSwipeStart(-1)).toBe(false);
  });

  it("waits for real movement before choosing an axis", () => {
    expect(edgeSwipeAxis(0, 0)).toBe("undecided");
    expect(edgeSwipeAxis(EDGE_SWIPE_INTENT_PX - 1, 0)).toBe("undecided");
    expect(edgeSwipeAxis(EDGE_SWIPE_INTENT_PX, 0)).toBe("horizontal");
  });

  it("does not fight vertical scrolling", () => {
    expect(edgeSwipeAxis(20, 40)).toBe("vertical");
    expect(edgeSwipeAxis(20, 14)).toBe("vertical");
    expect(edgeSwipeOpensSidebar(80, 60)).toBe(false);
  });

  it("ignores leftward and stationary gestures", () => {
    expect(edgeSwipeAxis(-40, 2)).toBe("vertical");
    expect(edgeSwipeOpensSidebar(0, 0)).toBe(false);
  });

  it("opens only after a deliberate horizontal swipe", () => {
    expect(edgeSwipeOpensSidebar(30, 2)).toBe(false);
    expect(edgeSwipeOpensSidebar(56, 8)).toBe(true);
    expect(edgeSwipeOpensSidebar(120, 10)).toBe(true);
  });
});
