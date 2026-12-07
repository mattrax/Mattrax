export type TableRowBox = {
  index: number;
  top: number;
  bottom: number;
};

/**
 * Pick the row the pointer belongs to.
 *
 * A pointer inside a row always wins. Between rows (a divider, the gutter
 * beside a checkbox) the nearest row wins, so the highlight glides instead of
 * blinking out while the pointer crosses a 1px seam. Outside the rows (the
 * header, the space under the last row) nothing lights: the highlight fades
 * where it is, as a hover-only affordance should.
 */
export function pickHoveredRow(rows: readonly TableRowBox[], y: number): TableRowBox | null {
  if (rows.length === 0) return null;

  const first = rows.at(0)!;
  const last = rows.at(-1)!;

  if (y < first.top - 1 || y > last.bottom + 1) return null;

  let nearest: TableRowBox | null = null;
  let nearestDistance = Number.POSITIVE_INFINITY;

  for (const row of rows) {
    if (y >= row.top && y <= row.bottom) return row;

    const distance = y < row.top ? row.top - y : y - row.bottom;

    if (distance < nearestDistance) {
      nearest = row;
      nearestDistance = distance;
    }
  }

  return nearest;
}

export type TableSelectionBlock = {
  /** Stable across a run growing at either end, so its fill can animate. */
  key: string;
  top: number;
  height: number;
  roundTop: boolean;
  roundBottom: boolean;
};

/**
 * Merge contiguous selected rows into one block, like a spreadsheet selection.
 *
 * Only the part inside the rendered window is drawn, but the rounding follows
 * the real ends of the run: a run that continues above the window keeps square
 * corners, so a virtualised table never shows a rounded edge mid-selection.
 */
export function getTableSelectionBlocks(input: {
  rowCount: number;
  isSelected: (index: number) => boolean;
  offsets: readonly number[];
  start: number;
  end: number;
}): TableSelectionBlock[] {
  const { rowCount, isSelected, offsets, start, end } = input;

  if (rowCount === 0 || end <= start) return [];

  const blocks: TableSelectionBlock[] = [];
  let index = 0;

  while (index < rowCount) {
    if (!isSelected(index)) {
      index++;
      continue;
    }

    const runStart = index;

    while (index < rowCount && isSelected(index)) index++;

    const runEnd = index;

    if (runEnd <= start || runStart >= end) continue;

    const visibleStart = Math.max(runStart, start);
    const visibleEnd = Math.min(runEnd, end);
    const top = offsets[visibleStart] ?? visibleStart * 40;
    const bottom = offsets[visibleEnd] ?? visibleEnd * 40;

    blocks.push({
      key: `${runStart}-${runEnd}`,
      top,
      height: Math.max(1, bottom - top),
      roundTop: visibleStart === runStart,
      roundBottom: visibleEnd === runEnd,
    });
  }

  return blocks;
}
