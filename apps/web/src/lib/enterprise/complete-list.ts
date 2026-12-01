import { LEGACY_LIST_MAX_LIMIT } from "@mattrax/enterprise-domain/client";
import type { LegacyListQuery } from "@mattrax/enterprise-domain/client";

/**
 * The page window part of a legacy-list query key. Two callers asking for
 * different windows must not share a cache entry, and the key has to name the
 * window the client actually requests (which defaults to the capped page).
 */
export const legacyListWindow = (query?: LegacyListQuery): readonly [number, number] => [
  query?.limit ?? LEGACY_LIST_MAX_LIMIT,
  query?.offset ?? 0,
];

/**
 * Rows a comparison may read before it gives up and reports the collection as
 * not comparable. Large enough for a real fleet, small enough that an
 * accidental run cannot exhaust memory.
 */
export const COMPLETE_LIST_MAX_ROWS = 10_000;

export type CompleteList<Row> = {
  readonly rows: ReadonlyArray<Row>;
  readonly total: number;
  /** False when the tenant has more rows than {@link COMPLETE_LIST_MAX_ROWS}. */
  readonly complete: boolean;
};

/**
 * Read every page of a legacy collection for a caller that must compare all
 * rows (the restore preview). Each request stays within the server's page cap,
 * so the work is bounded per request, and a collection past the row ceiling is
 * reported as incomplete instead of being silently compared as a subset.
 */
export const collectAllPages = async <Row>(
  load: (
    offset: number,
    limit: number,
  ) => PromiseLike<{ items: ReadonlyArray<Row>; total: number }>,
  maxRows: number = COMPLETE_LIST_MAX_ROWS,
): Promise<CompleteList<Row>> => {
  const rows: Row[] = [];
  let total = 0;
  let offset = 0;

  while (offset < maxRows) {
    const page = await load(offset, LEGACY_LIST_MAX_LIMIT);

    total = page.total;
    rows.push(...page.items);

    if (page.items.length === 0 || rows.length >= total) break;

    offset += page.items.length;
  }

  return { rows, total, complete: rows.length >= total };
};
