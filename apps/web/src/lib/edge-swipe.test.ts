import { describe, expect, it } from "vitest";
import {
  EDGE_SWIPE_INTENT_PX,
  EDGE_SWIPE_OPEN_PX,
  EDGE_SWIPE_START_PX,
  edgeSwipeAxis,
  edgeSwipeOpensSidebar,
  isEdgeSwipeBlockedTarget,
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

  it("cancels leftward and stationary gestures", () => {
    expect(edgeSwipeAxis(-40, 2)).toBe("cancelled");
    expect(edgeSwipeOpensSidebar(0, 0)).toBe(false);
  });

  it("opens only after a deliberate horizontal swipe", () => {
    expect(edgeSwipeOpensSidebar(EDGE_SWIPE_OPEN_PX - 1, 2)).toBe(false);
    expect(edgeSwipeOpensSidebar(EDGE_SWIPE_OPEN_PX, 8)).toBe(true);
    expect(edgeSwipeOpensSidebar(120, 10)).toBe(true);
  });

  it("does not treat a missing target as a blocked one", () => {
    type FakeMatch = { readonly matched: true };
    const target = (closest: FakeMatch | null) => ({ closest: () => closest });

    expect(isEdgeSwipeBlockedTarget(null)).toBe(false);
    expect(isEdgeSwipeBlockedTarget(target(null))).toBe(false);
    expect(isEdgeSwipeBlockedTarget(target({ matched: true }))).toBe(true);
  });
});
