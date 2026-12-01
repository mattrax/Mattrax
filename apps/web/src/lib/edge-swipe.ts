/**
 * A left-edge swipe that opens the mobile navigation sheet.
 *
 * The gesture only starts in a narrow strip at the left edge, and only wins
 * once it is clearly more horizontal than vertical. That keeps it from
 * competing with vertical page scrolling or with a horizontal scroller the
 * finger happens to cross.
 */

/** How far from the left edge a touch may start, in CSS pixels. */
export const EDGE_SWIPE_START_PX = 24;

/** Movement needed before the gesture commits to an axis, in CSS pixels. */
export const EDGE_SWIPE_INTENT_PX = 12;

/** Horizontal travel that opens the sheet, in CSS pixels. */
export const EDGE_SWIPE_OPEN_PX = 56;

/** Horizontal movement must beat vertical movement by this ratio. */
export const EDGE_SWIPE_AXIS_RATIO = 1.5;

export type EdgeSwipeAxis = "undecided" | "horizontal" | "vertical" | "cancelled";

/** True when a touch begins in the strip that may start the gesture. */
export const isEdgeSwipeStart = (clientX: number): boolean =>
  clientX >= 0 && clientX <= EDGE_SWIPE_START_PX;

/**
 * Decide which way a touch is travelling.
 *
 * A rightward horizontal swipe is the only gesture that can open the sheet;
 * everything else is treated as vertical so the page can own it.
 */
export const edgeSwipeAxis = (deltaX: number, deltaY: number): EdgeSwipeAxis => {
  if (Math.max(Math.abs(deltaX), Math.abs(deltaY)) < EDGE_SWIPE_INTENT_PX) return "undecided";
  // Only a rightward gesture can reveal the sidebar; a leftward one is not a
  // vertical scroll, it is simply not ours.
  if (deltaX <= 0) return "cancelled";

  return deltaX > Math.abs(deltaY) * EDGE_SWIPE_AXIS_RATIO ? "horizontal" : "vertical";
};

/** True when the gesture has travelled far enough to reveal the sidebar. */
export const edgeSwipeOpensSidebar = (deltaX: number, deltaY: number): boolean =>
  edgeSwipeAxis(deltaX, deltaY) === "horizontal" && deltaX >= EDGE_SWIPE_OPEN_PX;

/** A matched element; only its presence matters to this check. */
export type EdgeSwipeMatch = object;

/** The part of an event target this gesture needs; Element satisfies it. */
export type EdgeSwipeTarget = {
  readonly closest: (selectors: string) => EdgeSwipeMatch | null;
};

/** Interactive controls that should keep their own drag/selection gesture. */
export const isEdgeSwipeBlockedTarget = (target: EdgeSwipeTarget | null): boolean =>
  target !== null &&
  target.closest(
    "input, textarea, select, button, a, [contenteditable='true'], [data-no-edge-swipe]",
  ) !== null;
