/** Row counts above this are left unanimated; a page change is never animated. */
export const ROW_MOVE_ANIMATION_LIMIT = 200;

/**
 * What a row-move render should do.
 *
 * - `skip` means no row geometry is read at all: the layout is virtualised,
 *   empty, under reduced motion, or too large to animate.
 * - `capture` records positions for the next render without animating. The
 *   caller defers those reads to an idle callback, so a page load or page
 *   change never forces layout in the frame callback.
 * - `animate` has a previous frame to compare against and may animate.
 */
export type RowMovePlan = "skip" | "capture" | "animate";

export function planRowMoveAnimation(input: {
  /** The table is mounted and is rendering its full (non-virtualised) rows. */
  readonly rendered: boolean;
  readonly rowCount: number;
  /** A captured frame exists for this page token. */
  readonly captured: boolean;
  readonly pageChanged: boolean;
  readonly reducedMotion: boolean;
  readonly maxRows?: number;
}): RowMovePlan {
  if (!input.rendered || input.rowCount === 0) return "skip";

  const maxRows = input.maxRows ?? ROW_MOVE_ANIMATION_LIMIT;

  if (input.reducedMotion || input.rowCount > maxRows) return "skip";

  return input.captured && !input.pageChanged ? "animate" : "capture";
}
