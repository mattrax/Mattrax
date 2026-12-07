import {
  createEffect,
  createMemo,
  createSignal,
  createUniqueId,
  For,
  onCleanup,
  onSettled,
  Show,
} from "solid-js";
import { useNavigate } from "~/lib/navigation";
import type { JSX } from "@solidjs/web";
import { Button } from "@mattrax/ui";
import {
  DropdownMenu,
  DropdownMenuCheckboxItem,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from "@mattrax/ui";
import { Input } from "@mattrax/ui";
import {
  ChevronDown,
  ChevronsUpDown,
  RefreshCw,
  Search as SearchIcon,
} from "~/components/ui/app-icons";
import { Checkbox, EmptyState, Kbd, LoadingState, Skeleton } from "@mattrax/ui";
import { Tooltip, TooltipContent, TooltipTrigger } from "@mattrax/ui";
import { announce } from "~/components/toast";
import { chord, sequence, useCommands } from "~/lib/commands";
import { applyRangeSelection, shouldOfferAllMatching } from "~/lib/table-selection";
import { cn } from "~/lib/utils";
import { QueryError } from "./common";
import { toggleVisibleColumnIds } from "./table-columns";
import { createPersistedSignal } from "~/lib/persisted-signal";
import {
  decodeTableColumnVisibility,
  readTableColumnVisibility,
  tableColumnVisibilityKey,
} from "~/lib/table-column-visibility";
import { planRowMoveAnimation } from "./row-move-animation";
import { getTableSelectionBlocks, pickHoveredRow } from "./table-hover";
import type { TableRowBox } from "./table-hover";
import {
  TABLE_COLUMN_OVERSCAN,
  TABLE_COLUMN_WIDTH,
  TABLE_HEADER_HEIGHT,
  TABLE_INITIAL_VIEWPORT_HEIGHT,
  TABLE_INITIAL_VIEWPORT_WIDTH,
  TABLE_MAX_RENDERED_COLUMNS,
  TABLE_MAX_VIEWPORT_HEIGHT,
  TABLE_ROW_HEIGHT,
  getTableRenderWindow,
  getTableLeadingColumnCount,
  shouldVirtualizeTableColumns,
  shouldVirtualizeTableRows,
} from "./table-render-window";

export type MdmColumn<T> = {
  id: string;
  header: string;
  /** Small glyph drawn before the header label. */
  icon?: (props: { class?: string }) => JSX.Element;
  class?: string;
  cell: (row: T) => JSX.Element;
  sort?: (row: T) => string | number | undefined | null;
  /** Server-side sort key when it differs from the column id. */
  sortId?: string;
  search?: (row: T) => string | undefined | null;
  /** Columns hidden by default can be enabled from the column picker. */
  defaultHidden?: boolean;
};

type SortState = { id: string; dir: "asc" | "desc" } | null;

export type MdmSortState = SortState;

/** Extra state handed to the bulk bar when the whole filtered set is selected. */
export type MdmBulkSelection = {
  allMatching: boolean;
  total: number;
  setAllMatching: (value: boolean) => void;
};

/**
 * Props every table needs: the rows, their columns and the empty state. The
 * base table filters and sorts those rows locally; callers that need a
 * different selection, query or column-state model compose one of the
 * wrappers below instead of widening this type.
 */
export type MdmBaseTableProps<T> = MdmColumnStateProps & {
  rows: readonly T[] | undefined;
  columns: MdmColumn<T>[];
  empty: JSX.Element;
  /**
   * When set, the row becomes a pointer target for navigation. Keyboard users
   * follow the link rendered in the name cell, so the row itself is neither
   * focusable nor a second tab stop.
   */
  rowHref?: (row: T) => string;
  loading?: boolean;
  /**
   * A background refetch is in flight while the previous rows stay visible.
   * The body dims, the toolbar shows a "Refreshing…" pill and the table reports
   * `aria-busy`, so a filter change never looks like a settled empty result.
   */
  isFetching?: boolean;
  /** Reloads the current page; adds a Refresh button and an `R` shortcut. */
  onRefresh?: () => void;
  error?: unknown;
  searchPlaceholder?: string;
  /**
   * Extra control rendered beside the search box (for example the fleet's
   * starts-with/contains match mode). It shares the toolbar row so it stays
   * adjacent to the input it modifies.
   */
  searchAdornment?: JSX.Element;
  /**
   * Controls rendered on the search row itself: a split FilterBar (its applied
   * chips wrap onto their own row) and the page's sort/view actions. Pages
   * that only need a second row keep using `toolbar`.
   */
  inlineToolbar?: JSX.Element;
  /** Extra controls rendered below the search row (warnings, export, …). */
  toolbar?: JSX.Element;
  /** Accessible name for the table. */
  caption?: string;
  /**
   * Show the leading row-number column. Server tables paginated by offset pass
   * their offset via {@link rowNumberStart} so numbering continues.
   */
  rowNumbers?: boolean;
  /** Rows before the current page, used to number an offset-paginated table. */
  rowNumberStart?: number;
};

/** Total row count shared by selection ("all matching") and server paging. */
export type MdmTotalProps = {
  /** Total number of rows on the server; enables the "showing x of y" label. */
  total?: number;
};

/**
 * Selection seam. Checkboxes and the bulk bar only exist for a table that opts
 * into this group; the base table stays read-only.
 */
export type MdmSelectionProps<T> = MdmTotalProps & {
  /**
   * Bulk action bar contents. `select` replaces the current selection with the
   * given row ids, which lets an action keep the rows that failed selected.
   */
  actions?: (
    selected: T[],
    clear: () => void,
    select: (ids: readonly string[]) => void,
    selection: MdmBulkSelection,
  ) => JSX.Element;
  /**
   * Whether the table offers bulk selection. Read-only roles still see every
   * row but get no checkboxes or selection action bar.
   */
  selectable?: boolean;
  /**
   * Controlled selection for pickers whose checkboxes represent membership
   * (group devices and policies) rather than a transient bulk selection. The
   * parent owns the set, so ids that are not on the current page are kept.
   */
  selectedIds?: () => ReadonlySet<string>;
  onSelectedChange?: (ids: ReadonlySet<string>) => void;
  /**
   * Changes whenever the parent's filter changes. A different value clears the
   * selection (and an all-matching choice) even if the page happens to contain
   * the same ids. Controlled membership tables ignore it.
   */
  selectionKey?: string;
};

/**
 * Column-state seam. A table without this group keeps visibility in memory;
 * with it, the picker either persists locally under `storageKey` or follows
 * the parent's saved view through the controlled pair.
 */
export type MdmColumnStateProps = {
  /** Persist column visibility under this key. */
  storageKey?: string;
  /**
   * Exact visible column ids when the parent owns column state (a saved view).
   * When omitted the table keeps its own selection, persisted under
   * `storageKey`.
   */
  visibleColumnIds?: () => ReadonlyArray<string> | undefined;
  /** Receives the next visible ids when a controlled table's picker changes. */
  onVisibleColumnsChange?: (ids: string[]) => void;
};

/**
 * Controlled search seam. A client table can hand its search to the parent to
 * reuse the parent's filter state; a server table always uses this pair.
 */
export type MdmSearchControlProps = {
  searchValue?: string;
  onSearchChange?: (value: string) => void;
};

/**
 * Server-query seam. `server` disables the built-in client-side
 * filtering/sorting so the parent can drive both through the API.
 */
export type MdmServerQueryProps = MdmSearchControlProps &
  MdmTotalProps & {
    sortValue?: MdmSortState;
    onSortChange?: (value: MdmSortState) => void;
    /**
     * Loads the next page when the reader nears the end of the table. The
     * sentinel row over-fetches by a few hundred pixels, so a fast scroll never
     * waits on the network at the exact bottom of the list.
     */
    onLoadMore?: () => void;
    /** Whether another page exists; hides the sentinel at the end of the list. */
    hasMore?: boolean;
    /** A next-page request is in flight; disables the sentinel. */
    isLoadingMore?: boolean;
    /** The last next-page request failed; the sentinel offers a retry. */
    loadMoreError?: boolean;
    /**
     * The number of pages loaded by an infinite parent. A larger value than the
     * previous render is an append: loaded ids keep their scroll position and
     * selection, instead of looking like a filter change.
     */
    pageToken?: number;
  };

/** Compatibility bag accepted by {@link MdmTable}. New callers compose a wrapper. */
export type MdmTableProps<T> = MdmBaseTableProps<T> & {
  mode?: "client" | "server";
} & Partial<MdmSelectionProps<T>> &
  MdmServerQueryProps;

/** Selection plus column persistence. */
export type MdmSelectionTableProps<T> = MdmBaseTableProps<T> &
  MdmSelectionProps<T> &
  MdmSearchControlProps;

/** Server query plus optional selection and column persistence. */
export type MdmServerTableProps<T> = MdmBaseTableProps<T> &
  MdmServerQueryProps &
  Partial<MdmSelectionProps<T>>;

/** Base table whose column visibility is persisted or externally controlled. */
export type MdmPersistentColumnsTableProps<T> = MdmBaseTableProps<T>;

export function MdmTable<T extends { id: string; name?: string }>(props: MdmTableProps<T>) {
  const [selected, setSelected] = createSignal<Record<string, true>>({});
  const [allMatching, setAllMatching] = createSignal(false);
  const [internalSearch, setInternalSearch] = createSignal("");
  const [internalSort, setInternalSort] = createSignal<SortState>(null);
  const [activeRow, setActiveRow] = createSignal(-1);
  const [tableFocused, setTableFocused] = createSignal(false);
  const [pendingRowFocus, setPendingRowFocus] = createSignal<number | null>(null);
  // Shift-click / Shift+Space anchor. The anchor is a row id, not an index, so
  // it survives sorting and filtering of the visible rows.
  const [selectionAnchor, setSelectionAnchor] = createSignal<string | null>(null);
  let rangeGesture = false;
  // The server cannot see the platform; keep the SSR hint stable ("CtrlF")
  // and switch to the Mac glyph after hydration so both trees match.
  const [modKey, setModKey] = createSignal("Ctrl");
  const [rowNumbersVisible, setRowNumbersVisible] = createSignal(true);

  const [hidden, setHidden] = createPersistedSignal<Record<string, boolean>>({
    key: props.storageKey ? tableColumnVisibilityKey(props.storageKey) : undefined,
    initial: readTableColumnVisibility(props.storageKey),
    decode: decodeTableColumnVisibility,
  });

  const navigate = useNavigate();
  let searchRef: HTMLDivElement | undefined;
  let tableRef: HTMLTableElement | undefined;
  let viewportRef: HTMLDivElement | undefined;
  let rowHoverLayerRef: HTMLDivElement | undefined;
  const rowRefs = new Map<string, HTMLTableRowElement>();
  const captionId = createUniqueId();
  // One fill glides between body rows. The pointer's last position is kept so
  // a scroll (rows sliding under a still cursor) can re-pick the row now under
  // it, the way the browser's own :hover behaves.
  const [hoveredRow, setHoveredRow] = createSignal<{
    index: number;
    top: number;
    height: number;
  } | null>(null);
  const [hoverVisible, setHoverVisible] = createSignal(false);
  const [hoverSnap, setHoverSnap] = createSignal(true);
  const hoverIndex = () => (hoverVisible() ? (hoveredRow()?.index ?? null) : null);
  let pointerPosition: { x: number; y: number } | null = null;
  let hoverFrame: number | undefined;
  let hoverSnapFrame: number | undefined;
  const [viewportHeight, setViewportHeight] = createSignal(TABLE_INITIAL_VIEWPORT_HEIGHT);
  const [viewportWidth, setViewportWidth] = createSignal(TABLE_INITIAL_VIEWPORT_WIDTH);
  const [scrollTop, setScrollTop] = createSignal(0);
  const [scrollLeft, setScrollLeft] = createSignal(0);
  const [rowHeights, setRowHeights] = createSignal<Record<string, number>>({});
  let viewportResizeObserver: ResizeObserver | undefined;
  let rowResizeObserver: ResizeObserver | undefined;
  let scrollFrame: number | undefined;
  let latestScrollTop = 0;
  let latestScrollLeft = 0;
  const [loadMoreSentinel, setLoadMoreSentinel] = createSignal<HTMLElement | undefined>();
  let loadMoreObserver: IntersectionObserver | undefined;
  let loadMoreRequested = false;

  const serverMode = () => props.mode === "server";
  const selectable = () => props.selectable ?? true;
  const rowNumberColumn = () => (props.rowNumbers ?? true) && rowNumbersVisible();

  onSettled(() => {
    const media = window.matchMedia("(min-width: 640px)");
    const update = () => setRowNumbersVisible(media.matches);

    update();
    media.addEventListener("change", update);
    return () => media.removeEventListener("change", update);
  });

  /** Client tables can still hand search to the parent (to reuse its filter). */
  const parentSearch = () =>
    !serverMode() && props.searchValue !== undefined && props.onSearchChange !== undefined;

  const controlled = () => props.selectedIds !== undefined && props.onSelectedChange !== undefined;

  const isSelected = (id: string) =>
    controlled() ? (props.selectedIds?.()?.has(id) ?? false) : Boolean(selected()[id]);

  const search = () =>
    serverMode() || parentSearch() ? (props.searchValue ?? "") : internalSearch();

  const setSearch = (value: string) => {
    if (serverMode() || parentSearch()) props.onSearchChange?.(value);
    else setInternalSearch(value);
  };

  const sort = () => (serverMode() ? (props.sortValue ?? null) : internalSort());

  const setSort = (value: SortState) => {
    if (serverMode()) props.onSortChange?.(value);
    else setInternalSort(value);
  };

  const isColumnVisible = (column: MdmColumn<T>) => {
    const external = props.visibleColumnIds?.();

    if (external !== undefined) return external.includes(column.id);

    return hidden()[column.id] === false || (!hidden()[column.id] && !column.defaultHidden);
  };

  /** Visibility for a candidate map, used before the map is committed. */
  const visibleIn = (state: Record<string, boolean>, column: MdmColumn<T>) =>
    state[column.id] === false || (!state[column.id] && !column.defaultHidden);

  const visibleColumns = createMemo(() => props.columns.filter(isColumnVisible));

  const sortColumnId = (column: MdmColumn<T>) => column.sortId ?? column.id;

  const rows = createMemo(() => {
    if (serverMode()) return [...(props.rows ?? [])];
    const term = search().trim().toLowerCase();
    let result = [...(props.rows ?? [])];

    if (term)
      result = result.filter(
        (row) =>
          props.columns.some((col) =>
            (col.search?.(row) ?? String(col.sort?.(row) ?? "")).toLowerCase().includes(term),
          ) || row.name?.toLowerCase().includes(term),
      );
    const current = sort();

    if (current) {
      const col = props.columns.find((item) => sortColumnId(item) === current.id);
      result.sort(
        (a, b) =>
          String(col?.sort?.(a) ?? "").localeCompare(String(col?.sort?.(b) ?? ""), undefined, {
            numeric: true,
          }) * (current.dir === "asc" ? 1 : -1),
      );
    }

    return result;
  });

  /**
   * A larger loaded-page count is an append. An explicit token is sturdier than
   * guessing from an id prefix, which a filter can coincidentally produce.
   */
  const appendedPage = (previous: number | undefined, next: number | undefined) =>
    previous !== undefined && next !== undefined && next > previous;

  // An infinite table virtualizes from its first page. Crossing the threshold
  // on a later append would otherwise replace page scrolling with a fresh inner
  // scroller at scrollTop 0 and throw the reader back to the top.
  const virtualized = () =>
    props.onLoadMore !== undefined || shouldVirtualizeTableRows(rows().length);
  const hasTable = () => !props.error && !props.loading && rows().length > 0;

  createEffect(
    () => hasTable(),
    (visible) => {
      if (visible) return;

      viewportResizeObserver?.disconnect();
      viewportResizeObserver = undefined;
      viewportRef = undefined;
    },
  );

  // The sentinel lives inside the table's scroll region, but the observer uses
  // the implicit root so ancestor clipping works whether the table scrolls
  // itself (virtualized) or lets the page scroll. A non-virtualized table that
  // observed itself as root would see the sentinel immediately.
  createEffect(
    () => ({
      sentinel: loadMoreSentinel(),
      loading: props.isLoadingMore,
      observe:
        Boolean(props.onLoadMore) &&
        props.hasMore !== false &&
        !props.isLoadingMore &&
        !props.loadMoreError &&
        typeof IntersectionObserver !== "undefined",
    }),
    ({ sentinel, loading, observe }) => {
      loadMoreObserver?.disconnect();
      loadMoreObserver = undefined;

      if (!loading) loadMoreRequested = false;
      if (!sentinel || !observe) return;

      loadMoreObserver = new IntersectionObserver(
        (entries) => {
          if (
            loadMoreRequested ||
            props.isLoadingMore ||
            props.loadMoreError ||
            !entries.some((entry) => entry.isIntersecting)
          )
            return;

          loadMoreRequested = true;
          props.onLoadMore?.();
        },
        { root: null, rootMargin: "0px 0px 600px 0px" },
      );
      loadMoreObserver.observe(sentinel);
    },
  );

  onCleanup(() => {
    loadMoreObserver?.disconnect();
    loadMoreObserver = undefined;
  });

  /** Prefix sums turn binary search into a row range without per-scroll layout reads. */
  const rowOffsets = createMemo(() => {
    const allRows = rows();
    const offsets = new Array<number>(allRows.length + 1);
    const heights = rowHeights();
    offsets[0] = 0;

    for (let index = 0; index < allRows.length; index++) {
      offsets[index + 1] = offsets[index] + (heights[allRows[index]!.id] ?? TABLE_ROW_HEIGHT);
    }

    return offsets;
  });

  const renderWindow = createMemo(() =>
    virtualized()
      ? getTableRenderWindow({
          rowCount: rows().length,
          offsets: rowOffsets(),
          scrollTop: scrollTop(),
          viewportHeight: Math.max(1, viewportHeight() - TABLE_HEADER_HEIGHT),
          focusIndex: activeRow(),
        })
      : { start: 0, end: rows().length, top: 0, bottom: 0 },
  );

  const renderedRows = createMemo(() => rows().slice(renderWindow().start, renderWindow().end));

  /**
   * Contiguous selected rows share one rounded fill, drawn under the hover
   * highlight. Only the visible slice is rendered, but rounding follows the
   * real ends of the run so a virtualised scroll never rounds mid-selection.
   */
  const selectionBlocks = createMemo(() =>
    getTableSelectionBlocks({
      rowCount: rows().length,
      isSelected: (index) => {
        const row = rows()[index];
        return row ? isSelected(row.id) : false;
      },
      offsets: rowOffsets(),
      start: renderWindow().start,
      end: renderWindow().end,
    }),
  );

  const firstRowHighlighted = () => {
    const first = rows()[0];
    return Boolean(first && (hoverIndex() === 0 || isSelected(first.id)));
  };

  const measureRowBoxes = () => {
    const table = tableRef;
    if (!table) return [] as TableRowBox[];

    const tableTop = table.getBoundingClientRect().top;

    return [...table.querySelectorAll<HTMLTableRowElement>("tbody tr[data-row-id]")].map((row) => {
      const index = Number(row.dataset.rowIndex);
      const rect = row.getBoundingClientRect();

      return { index, top: rect.top - tableTop, bottom: rect.bottom - tableTop };
    });
  };

  /** Move the fill, snapping a fresh entry into place and gliding afterwards. */
  const showRowHover = (next: { index: number; top: number; height: number } | null) => {
    if (!next) {
      setHoverVisible(false);
      return;
    }

    const current = hoveredRow();
    if (
      hoverVisible() &&
      current &&
      current.index === next.index &&
      Math.abs(current.top - next.top) < 0.5 &&
      Math.abs(current.height - next.height) < 0.5
    )
      return;

    if (!hoverVisible()) {
      // A row entered from empty space fades in where it is; it must not glide
      // over from whatever row the pointer last left.
      setHoverSnap(true);
      setHoveredRow(next);
      setHoverVisible(true);
      if (hoverSnapFrame !== undefined) cancelAnimationFrame(hoverSnapFrame);
      hoverSnapFrame = requestAnimationFrame(() => {
        hoverSnapFrame = undefined;
        setHoverSnap(false);
      });
      return;
    }

    setHoveredRow(next);
  };

  const showRowHoverForElement = (row: HTMLTableRowElement) => {
    const table = tableRef;
    if (!table) return;

    const index = Number(row.dataset.rowIndex);
    if (!Number.isInteger(index)) return;

    const tableTop = table.getBoundingClientRect().top;
    const rect = row.getBoundingClientRect();

    showRowHover({ index, top: rect.top - tableTop, height: rect.height });
  };

  const updateRowHover = () => {
    const table = tableRef;
    const pointer = pointerPosition;
    if (!table || !pointer) return;

    const tableRect = table.getBoundingClientRect();
    const tops = measureRowBoxes();
    const picked = pickHoveredRow(tops, pointer.y - tableRect.top);

    // The radial highlight follows the pointer inside the row.
    rowHoverLayerRef?.style.setProperty("--table-hover-x", `${pointer.x - tableRect.left}px`);

    if (!picked) {
      showRowHover(null);
      return;
    }

    const row = table.querySelector<HTMLTableRowElement>(
      `tbody tr[data-row-index="${picked.index}"]`,
    );
    if (!row) {
      showRowHover(null);
      return;
    }

    showRowHover({
      index: picked.index,
      top: picked.top,
      height: picked.bottom - picked.top,
    });
  };

  const queueRowHover = () => {
    if (hoverFrame !== undefined) return;
    hoverFrame = requestAnimationFrame(() => {
      hoverFrame = undefined;
      updateRowHover();
    });
  };

  // Rows moving without the pointer are a different set: the fill leaves
  // rather than staying on an index that now names another record.
  createEffect(
    () => rows(),
    () => showRowHover(null),
  );

  onCleanup(() => {
    if (hoverFrame !== undefined) cancelAnimationFrame(hoverFrame);
    if (hoverSnapFrame !== undefined) cancelAnimationFrame(hoverSnapFrame);
  });

  const tabRowIndex = createMemo(() => {
    const active = activeRow();
    const window = renderWindow();

    return active >= window.start && active < window.end ? active : window.start;
  });
  /**
   * Every virtualised column uses the same nominal width.
   *
   * Measuring the rendered columns makes the offset model depend on the table
   * width, and the spacer cells derived from those offsets change that width:
   * the loop never settles and rows are recreated continuously. A fixed width
   * also lets the matching `table-layout: fixed` keep the rendered cells in
   * step with the model instead of sizing to whatever content happens to be
   * mounted.
   */
  const columnOffsets = createMemo(() => {
    const count = visibleColumns().length;
    const offsets = new Array<number>(count + 1);
    offsets[0] = 0;

    for (let index = 0; index < count; index++)
      offsets[index + 1] = offsets[index] + TABLE_COLUMN_WIDTH;

    return offsets;
  });
  const columnMode = createMemo<"off" | "fit" | "window">(() => {
    if (!shouldVirtualizeTableColumns(visibleColumns().length)) return "off";

    return (columnOffsets().at(-1) ?? 0) > viewportWidth() ? "window" : "fit";
  });
  const columnsVirtualized = () => columnMode() === "window";
  const columnWindow = createMemo(() =>
    columnsVirtualized()
      ? getTableRenderWindow({
          rowCount: visibleColumns().length,
          offsets: columnOffsets(),
          scrollTop: scrollLeft(),
          viewportHeight: viewportWidth(),
          overscan: TABLE_COLUMN_OVERSCAN,
          maxRows: TABLE_MAX_RENDERED_COLUMNS,
        })
      : { start: 0, end: visibleColumns().length, top: 0, bottom: 0 },
  );
  const renderedColumns = createMemo(() =>
    visibleColumns().slice(columnWindow().start, columnWindow().end),
  );
  const leadingColumnCount = () =>
    getTableLeadingColumnCount({
      selectable: selectable(),
      rowNumbers: props.rowNumbers ?? true,
      rowNumbersVisible: rowNumbersVisible(),
    });
  const columnCount = () => leadingColumnCount() + visibleColumns().length;
  const renderedColumnCount = () =>
    leadingColumnCount() +
    renderedColumns().length +
    (columnWindow().top > 0 ? 1 : 0) +
    (columnWindow().bottom > 0 ? 1 : 0);

  const observeRow = (element: HTMLTableRowElement) => {
    if (!virtualized() || typeof ResizeObserver === "undefined") return;

    rowResizeObserver ??= new ResizeObserver((entries) => {
      if (!virtualized()) return;

      const updates: Record<string, number> = {};

      for (const entry of entries) {
        const id = (entry.target as HTMLElement).dataset.rowId;
        const height = Math.max(TABLE_ROW_HEIGHT, Math.ceil(entry.contentRect.height));

        if (id && height > 0) updates[id] = height;
      }

      setRowHeights((previous) => {
        let changed = false;
        const next = { ...previous };

        for (const [id, height] of Object.entries(updates)) {
          if (next[id] === height) continue;
          next[id] = height;
          changed = true;
        }

        return changed ? next : previous;
      });
    });
    rowResizeObserver.observe(element);
  };

  const createRowRef = (id: string) => {
    let element: HTMLTableRowElement | undefined;

    onCleanup(() => {
      if (!element) return;

      rowResizeObserver?.unobserve(element);
      if (rowRefs.get(id) === element) rowRefs.delete(id);
    });

    return (next: HTMLTableRowElement) => {
      element = next;
      rowRefs.set(id, next);
      observeRow(next);
    };
  };

  createEffect(
    () => virtualized(),
    (isVirtualized) => {
      if (isVirtualized) {
        if (typeof ResizeObserver !== "undefined") {
          for (const element of rowRefs.values()) observeRow(element);
        }

        return;
      }

      rowResizeObserver?.disconnect();
      setRowHeights({});
    },
  );

  createEffect(
    () => ({
      order: rows()
        .map((row) => row.id)
        .join("\u0000"),
      pageToken: props.pageToken,
    }),
    (state, previous) => {
      if (
        previous &&
        (state.order === previous.order || appendedPage(previous.pageToken, state.pageToken))
      )
        return;

      setPendingRowFocus(null);
      if (viewportRef) viewportRef.scrollTop = 0;
      setScrollTop(0);
    },
  );

  createEffect(
    () =>
      visibleColumns()
        .map((column) => column.id)
        .join("\u0000"),
    (order, previous) => {
      if (order === previous) return;
      if (viewportRef) viewportRef.scrollLeft = 0;
      setScrollLeft(0);
    },
  );

  /**
   * Selection is scoped to the visible row set. When a filter, page or search
   * changes the visible ids, ids that are no longer on screen must not linger
   * in the action bar, and an "all matching" selection no longer describes the
   * rows the operator is looking at. Re-ordering the same ids keeps both.
   */
  createEffect(
    () => {
      const ids = rows().map((row) => row.id);

      return {
        set: [...ids].sort().join("\u0000"),
        pageToken: props.pageToken,
      };
    },
    (state, previous) => {
      // Loading another page appends rows; re-sorting keeps every id. Neither
      // invalidates a tick the reader already made.
      if (
        previous &&
        (state.set === previous.set || appendedPage(previous.pageToken, state.pageToken))
      )
        return;

      setAllMatching(false);

      if (!controlled()) setSelected({});
    },
  );

  createEffect(
    () => props.selectionKey,
    (key, previous) => {
      if (previous === undefined || key === previous || controlled()) return;
      setSelected({});
      setAllMatching(false);
      setSelectionAnchor(null);
    },
  );

  // Row-move FLIP. Each render records where every row sits; the next render
  // speaks the previous position back as a transform before paint. Web
  // Animations only touch `transform`, and `fill: none` means a finished move
  // leaves no containing block behind for fixed-position UI (the bulk bar) and
  // cannot affect hit-testing once it settles.
  //
  // Geometry reads are not free: a full fleet row table would force layout for
  // every row after each render, including renders that cannot animate. The
  // first frame and each page change only capture (on an idle callback), and a
  // reduced-motion, virtualised or oversized table skips geometry entirely.
  const rowAnimations = new WeakMap<HTMLElement, Animation>();
  let rowTops = new Map<string, number>();
  let rowTopsCaptured = false;
  let rowTopsPageToken: typeof props.pageToken;
  let rowMoveFrame: number | undefined;
  let rowCaptureHandle: number | undefined;

  const reducedMotion = () =>
    typeof window !== "undefined" && window.matchMedia("(prefers-reduced-motion: reduce)").matches;

  const resetRowTops = () => {
    rowTops = new Map();
    rowTopsCaptured = false;
    rowTopsPageToken = undefined;
  };

  const cancelScheduledCapture = () => {
    if (rowCaptureHandle === undefined) return;

    if (typeof window !== "undefined" && typeof window.cancelIdleCallback === "function")
      window.cancelIdleCallback(rowCaptureHandle);
    else clearTimeout(rowCaptureHandle);

    rowCaptureHandle = undefined;
  };

  /** Record positions outside the frame callback; never called when animating. */
  const captureRowTops = () => {
    rowCaptureHandle = undefined;
    const table = tableRef;

    if (!table || virtualized()) return;

    const elements = table.querySelectorAll<HTMLTableRowElement>("tbody tr[data-row-id]");
    const tableTop = table.getBoundingClientRect().top;
    const nextTops = new Map<string, number>();

    for (const element of elements) {
      const id = element.dataset.rowId;

      if (!id) continue;
      // Table-relative, so page scrolling between renders is not mistaken for
      // rows moving.
      nextTops.set(id, element.getBoundingClientRect().top - tableTop);
    }

    rowTops = nextTops;
    rowTopsCaptured = true;
    rowTopsPageToken = props.pageToken;
  };

  const scheduleRowTopsCapture = () => {
    if (rowCaptureHandle !== undefined || typeof window === "undefined") return;

    if (typeof window.requestIdleCallback === "function")
      rowCaptureHandle = window.requestIdleCallback(captureRowTops, { timeout: 500 });
    else rowCaptureHandle = window.setTimeout(captureRowTops, 0);
  };

  const animateRowMoves = () => {
    const table = tableRef;

    if (!table || virtualized()) {
      // The table is showing the loading skeleton or no rows; a later render
      // starts from a fresh capture instead of animating in from stale offsets.
      cancelScheduledCapture();
      resetRowTops();

      return;
    }

    const elements = table.querySelectorAll<HTMLTableRowElement>("tbody tr[data-row-id]");
    const plan = planRowMoveAnimation({
      rendered: true,
      rowCount: elements.length,
      captured: rowTopsCaptured,
      pageChanged: rowTopsPageToken !== props.pageToken,
      reducedMotion: reducedMotion(),
    });

    if (plan === "skip") {
      cancelScheduledCapture();
      resetRowTops();

      return;
    }

    if (plan === "capture") {
      // No geometry reads in this frame: the new layout is recorded when the
      // browser is idle, and the next render can animate from it.
      rowTops = new Map();
      rowTopsCaptured = false;
      rowTopsPageToken = props.pageToken;
      scheduleRowTopsCapture();

      return;
    }

    cancelScheduledCapture();

    const viewport = typeof window === "undefined" ? 0 : window.innerHeight;
    const tableTop = table.getBoundingClientRect().top;
    const nextTops = new Map<string, number>();
    const moves: Array<{ element: HTMLTableRowElement; delta: number }> = [];

    // Cancel before measuring: an interrupted move should snap to its settled
    // layout position, not accumulate transforms.
    for (const element of elements) {
      rowAnimations.get(element)?.cancel();
      rowAnimations.delete(element);
    }

    for (const element of elements) {
      const id = element.dataset.rowId;

      if (!id) continue;
      // Table-relative, so page scrolling between renders is not mistaken for
      // rows moving.
      const top = element.getBoundingClientRect().top - tableTop;

      nextTops.set(id, top);

      const previous = rowTops.get(id);

      if (previous === undefined) continue;
      const delta = previous - top;

      // A move of more than a viewport is a page change, not a re-sort or a
      // refetch; sliding that far would read as the whole table flying.
      if (Math.abs(delta) < 1 || Math.abs(delta) > viewport) continue;
      moves.push({ element, delta });
    }

    rowTops = nextTops;
    rowTopsCaptured = true;
    rowTopsPageToken = props.pageToken;

    for (const move of moves) {
      rowAnimations.set(
        move.element,
        move.element.animate(
          [{ transform: `translateY(${move.delta}px)` }, { transform: "none" }],
          { duration: 180, easing: "cubic-bezier(0.23, 1, 0.32, 1)" },
        ),
      );
    }
  };

  createEffect(
    () =>
      rows()
        .map((row) => row.id)
        .join("\u0000"),
    () => {
      // Track identity and order. The frame callback runs after Solid has
      // committed the new order but before the browser paints, so the move is
      // never shown as a jump first.
      if (typeof requestAnimationFrame === "undefined") return;

      if (rowMoveFrame !== undefined) cancelAnimationFrame(rowMoveFrame);
      rowMoveFrame = requestAnimationFrame(() => {
        rowMoveFrame = undefined;
        animateRowMoves();
      });
    },
  );

  onCleanup(() => {
    if (rowMoveFrame !== undefined) cancelAnimationFrame(rowMoveFrame);
    cancelScheduledCapture();
    if (scrollFrame !== undefined) cancelAnimationFrame(scrollFrame);
    viewportResizeObserver?.disconnect();
    rowResizeObserver?.disconnect();
    viewportRef = undefined;
    rowRefs.clear();
  });

  const selectedRows = createMemo(() => rows().filter((row) => isSelected(row.id)));
  const allSelected = () => rows().length > 0 && selectedRows().length === rows().length;

  // Keep exactly one row in the tab order, and never leave it pointing past
  // the end after a filter or page change.
  createEffect(
    () => rows().length,
    (length) => {
      if (length === 0) setActiveRow(-1);
      else if (activeRow() < 0 || activeRow() >= length) setActiveRow(0);
    },
  );

  createEffect(
    () => {
      const index = pendingRowFocus();
      const window = renderWindow();

      if (index === null || index < window.start || index >= window.end) return null;
      const row = rows()[index];

      return row ? { index, id: row.id } : null;
    },
    (target) => {
      if (!target) return;
      const element = rowRefs.get(target.id);

      if (!element) return;
      element.focus({ preventScroll: virtualized() });
      setPendingRowFocus(null);
    },
  );

  // Turning bulk actions off must also drop any selection made before the
  // permission changed (for example after switching roles in another tab).
  createEffect(
    () => selectable(),
    (enabled) => {
      if (!enabled && !controlled()) {
        setSelected({});
        setAllMatching(false);
      }
    },
  );
  const setControlled = (ids: ReadonlySet<string>) => props.onSelectedChange?.(ids);

  const clear = () => {
    setAllMatching(false);
    setSelectionAnchor(null);

    if (controlled()) setControlled(new Set());
    else setSelected({});
  };

  /**
   * Replace the selection with rows that are still on screen. Ids that are no
   * longer in the current page are dropped so the action bar can never count a
   * row the operator cannot see.
   */
  const select = (ids: readonly string[]) => {
    const available = new Set(rows().map((row) => row.id));
    const next = new Set([...ids].filter((id) => available.has(id)));

    setAllMatching(false);

    if (controlled()) setControlled(next);
    else setSelected(Object.fromEntries([...next].map((id) => [id, true] as const)));
  };

  onSettled(() => {
    if (/(Mac|iPhone|iPad|iPod)/i.test(navigator.userAgent)) setModKey("⌘");
  });

  const focusSearch = () => {
    const input = searchRef?.querySelector("input");

    input?.focus({ preventScroll: true });
    input?.select();
  };

  // Keyboard focus stays on a single row so the table is one tab stop, the
  // roving-tabindex pattern.

  const rowWindowAt = (top: number, focusIndex = activeRow()) =>
    virtualized()
      ? getTableRenderWindow({
          rowCount: rows().length,
          offsets: rowOffsets(),
          scrollTop: top,
          viewportHeight: Math.max(1, viewportHeight() - TABLE_HEADER_HEIGHT),
          focusIndex,
        })
      : { start: 0, end: rows().length, top: 0, bottom: 0 };

  const preserveFocusForScroll = (top: number) => {
    if (typeof document === "undefined" || !viewportRef) return;

    const focused = document.activeElement;
    let focusedRowId: string | undefined;

    for (const [id, element] of rowRefs) {
      if (!element.contains(focused)) continue;
      focusedRowId = id;
      break;
    }

    if (!focusedRowId) return;
    const focusedIndex = rows().findIndex((row) => row.id === focusedRowId);
    // Judge visibility against the rows the viewport actually shows. The
    // render window also reserves spare rows for a focused row beyond the
    // viewport; treating those as visible leaves focus on a row that is off
    // screen, and browsers scroll a moved focused node back into view, which
    // undoes the user's scroll (or a programmatic one). Move focus to the
    // viewport instead, keeping the row as the active roving index so
    // ArrowDown still resumes from it.
    const window = rowWindowAt(top, -1);

    if (focusedIndex >= 0 && (focusedIndex < window.start || focusedIndex >= window.end)) {
      setActiveRow(focusedIndex);
      viewportRef.focus({ preventScroll: true });
    }
  };

  const revealRow = (index: number) => {
    if (!virtualized() || !viewportRef) return;

    const offsets = rowOffsets();
    const currentTop = scrollTop();
    const visibleTop = currentTop + TABLE_HEADER_HEIGHT;
    const visibleBottom = currentTop + viewportHeight();
    const rowTop = TABLE_HEADER_HEIGHT + (offsets[index] ?? 0);
    const rowBottom = TABLE_HEADER_HEIGHT + (offsets[index + 1] ?? 0);
    let nextTop = currentTop;

    if (rowTop < visibleTop) nextTop = rowTop - TABLE_HEADER_HEIGHT;
    else if (rowBottom > visibleBottom) nextTop = rowBottom - viewportHeight();

    nextTop = Math.max(
      0,
      Math.min(nextTop, TABLE_HEADER_HEIGHT + (offsets.at(-1) ?? 0) - viewportHeight()),
    );

    if (nextTop === currentTop) return;
    viewportRef.scrollTop = nextTop;
    setScrollTop(nextTop);
  };

  const activateRow = (index: number) => {
    if (!rows()[index]) return;

    setActiveRow(index);
    setPendingRowFocus(index);
    revealRow(index);
  };

  const moveRow = (event: KeyboardEvent, index: number, row: T) => {
    if (!props.rowHref || event.defaultPrevented || event.isComposing) return;

    if (event.key === "ArrowDown" || event.key === "ArrowUp") {
      event.preventDefault();

      const next = Math.max(
        0,
        Math.min(rows().length - 1, index + (event.key === "ArrowDown" ? 1 : -1)),
      );

      activateRow(next);

      return;
    }

    if (event.key === "Enter" && props.rowHref) {
      event.preventDefault();
      navigate(props.rowHref(row));
    }
  };

  const onViewportKeyDown = (event: KeyboardEvent) => {
    if (
      event.target !== event.currentTarget ||
      event.defaultPrevented ||
      event.isComposing ||
      !props.rowHref ||
      rows().length === 0
    )
      return;

    if (event.key !== "ArrowDown" && event.key !== "ArrowUp") return;
    event.preventDefault();

    const window = renderWindow();
    const active = activeRow();
    const direction = event.key === "ArrowDown" ? 1 : -1;
    const next =
      active >= window.start && active < window.end
        ? Math.max(0, Math.min(rows().length - 1, active + direction))
        : direction > 0
          ? window.start
          : window.end - 1;

    activateRow(next);
  };

  const onTableKeyDown = (event: KeyboardEvent) => {
    if (event.defaultPrevented || event.isComposing) return;

    if ((event.metaKey || event.ctrlKey) && event.key.toLowerCase() === "a") {
      if (!selectable()) return;
      event.preventDefault();
      toggleAll();

      return;
    }
  };

  const onTableFocusIn = (event: FocusEvent) => {
    setTableFocused(true);
    const target =
      event.target instanceof Element
        ? event.target.closest<HTMLTableRowElement>("tr[data-row-id]")
        : null;
    const index = Number(target?.dataset.rowIndex);

    if (Number.isInteger(index) && index >= 0 && index < rows().length) {
      setActiveRow(index);
      if (target) showRowHoverForElement(target);
    }
  };

  /**
   * Escape is captured at the window so a primitive's dismissable layer cannot
   * swallow it first. Inside the search it clears the query; elsewhere in the
   * table it also drops the selection. Focus outside the table is untouched.
   */
  onSettled(() => {
    const onEscape = (event: KeyboardEvent) => {
      if (event.key !== "Escape" || event.defaultPrevented || event.isComposing) return;

      const target = event.target;
      const inSearch = target instanceof Node && Boolean(searchRef?.contains(target));

      if (
        !inSearch &&
        !(target instanceof Node && tableRef?.contains(target)) &&
        !(target instanceof Node && viewportRef?.contains(target))
      )
        return;

      if (!search() && selectedCount() === 0) return;

      event.preventDefault();
      event.stopPropagation();

      if (inSearch) setSearch("");
      else {
        setSearch("");
        clear();
      }
    };

    window.addEventListener("keydown", onEscape, true);

    return () => window.removeEventListener("keydown", onEscape, true);
  });

  // `R` refreshes the list, matching the legacy dashboard and the Refresh
  // button rendered next to the column picker. The search and selection
  // shortcuts are registered here so they appear in Cmd+K, not only in the
  // field's tooltip.
  useCommands(() => [
    ...(props.onRefresh
      ? [
          {
            id: "table-refresh",
            title: "Refresh list",
            subtitle: "Reload the rows from the server",
            group: "This page",
            shortcut: sequence("r"),
            enabled: () => !props.loading && !props.isFetching,
            run: () => props.onRefresh?.(),
          },
        ]
      : []),
    {
      id: "table-focus-search",
      title: "Search this list",
      subtitle: "Focus the table search; Escape clears it",
      group: "This page",
      shortcut: sequence("/"),
      run: focusSearch,
    },
    {
      id: "table-focus-search-mod",
      title: "Search this list",
      subtitle: "Same as pressing / in the table",
      group: "This page",
      shortcut: chord("f", { mod: true }),
      run: focusSearch,
    },
    {
      id: "table-clear",
      title: "Clear search and selection",
      subtitle: "Reset the table's search and checked rows",
      group: "This page",
      shortcut: chord("Escape"),
      enabled: () => Boolean(search()) || selectedCount() > 0,
      run: () => {
        setSearch("");
        clear();
      },
    },
    {
      id: "table-select-all",
      title: "Select all rows on this page",
      subtitle: "Toggle the table's checkbox column",
      group: "This page",
      shortcut: chord("a", { mod: true }),
      enabled: () => selectable() && rows().length > 0 && tableFocused(),
      run: () => toggleAll(),
    },
  ]);

  const toggleAll = () => {
    if (allMatching()) {
      clear();

      return;
    }

    if (controlled()) {
      const next = new Set(props.selectedIds?.() ?? []);
      const ids = rows().map((row) => row.id);

      if (allSelected()) for (const id of ids) next.delete(id);
      else for (const id of ids) next.add(id);
      setControlled(next);
      setSelectionAnchor(null);

      return;
    }

    if (allSelected()) {
      setSelected({});
      setSelectionAnchor(null);

      return;
    }

    const next: Record<string, true> = {};

    for (const row of rows()) next[row.id] = true;

    setSelected(next);
    setSelectionAnchor(null);
  };

  const toggleSort = (id: string) => {
    const current = sort();

    if (!current || current.id !== id) {
      setSort({ id, dir: "asc" });

      return;
    }

    setSort(current.dir === "asc" ? { id, dir: "desc" } : null);
  };

  const toggleRow = (row: T, checked: boolean) => {
    if (controlled()) {
      const result = applyRangeSelection({
        rows: rows(),
        selected: props.selectedIds?.() ?? new Set<string>(),
        anchorId: selectionAnchor(),
        targetId: row.id,
        checked,
        range: rangeGesture,
      });

      setControlled(result.ids);
      setSelectionAnchor(result.anchorId);
      rangeGesture = false;

      return;
    }

    // Narrowing an all-matching selection starts a new, explicit selection
    // from the rows on screen so the count always describes what is ticked.
    if (allMatching()) {
      const visibleSelection = new Set<string>();

      for (const visible of rows()) if (isSelected(visible.id)) visibleSelection.add(visible.id);

      const result = applyRangeSelection({
        rows: rows(),
        selected: visibleSelection,
        anchorId: selectionAnchor(),
        targetId: row.id,
        checked,
        range: rangeGesture,
      });

      const next: Record<string, true> = {};

      for (const id of result.ids) next[id] = true;
      setAllMatching(false);
      setSelected(next);
      setSelectionAnchor(result.anchorId);
      rangeGesture = false;

      return;
    }

    const result = applyRangeSelection({
      rows: rows(),
      selected: new Set(Object.keys(selected())),
      anchorId: selectionAnchor(),
      targetId: row.id,
      checked,
      range: rangeGesture,
    });

    const next: Record<string, true> = {};

    for (const id of result.ids) next[id] = true;
    setSelected(next);
    setSelectionAnchor(result.anchorId);
    rangeGesture = false;
  };

  /** Commit an externally owned column set and drop an ordering it hides. */
  const commitVisibleColumns = (ids: ReadonlyArray<string>) => {
    props.onVisibleColumnsChange?.([...ids]);

    const current = sort();

    if (!current) return;
    const column = props.columns.find((item) => sortColumnId(item) === current.id);

    // An ordering whose column is hidden has no visible cause, so clear it.
    if (!column || !ids.includes(column.id)) setSort(null);
  };

  /** Persist a visibility map and drop any sort whose column just disappeared. */
  const applyVisibility = (next: Record<string, boolean>) => {
    if (props.visibleColumnIds?.() !== undefined) {
      commitVisibleColumns(
        props.columns.filter((column) => visibleIn(next, column)).map((column) => column.id),
      );

      return;
    }

    setHidden(next);

    const current = sort();

    if (!current) return;
    const column = props.columns.find((item) => sortColumnId(item) === current.id);

    // An ordering whose column is hidden has no visible cause, so clear it.
    if (!column || !visibleIn(next, column)) setSort(null);
  };

  const showAllColumns = () =>
    applyVisibility(Object.fromEntries(props.columns.map((column) => [column.id, false])));

  /** Back to the columns' declared defaults (`defaultHidden` stays hidden). */
  const resetColumns = () => applyVisibility({});

  const toggleColumn = (column: MdmColumn<T>, visible: boolean) => {
    // The checkbox is disabled in this state; the guard also covers keyboard
    // activation and a stale picker after another tab changed the storage.
    if (!visible && visibleColumns().length === 1 && isColumnVisible(column)) {
      announce("Keep at least one column visible.");

      return;
    }

    const external = props.visibleColumnIds?.();

    if (external !== undefined) {
      commitVisibleColumns(toggleVisibleColumnIds(props.columns, external, column.id, visible));

      return;
    }

    applyVisibility({ ...hidden(), [column.id]: !visible });
  };

  const selectedCount = () =>
    allMatching()
      ? (props.total ?? selectedRows().length)
      : controlled()
        ? (props.selectedIds?.()?.size ?? 0)
        : Object.keys(selected()).length;

  const showSelectAllMatching = () =>
    shouldOfferAllMatching({
      controlled: controlled(),
      allMatching: allMatching(),
      allSelected: allSelected(),
      visible: rows().length,
      total: props.total,
    });

  createEffect(
    () => selectedCount(),
    (count) => {
      if (count > 0) setStatusText(`${count} selected`);
    },
  );

  /**
   * Row counts are announced once they settle. Client-side filtering fires on
   * every keystroke, so a debounce keeps the live region from narrating each
   * character typed into the search box.
   */
  const [statusText, setStatusText] = createSignal("");
  let statusTimer: ReturnType<typeof setTimeout> | undefined;
  onCleanup(() => clearTimeout(statusTimer));
  createEffect(
    () => ({ loading: Boolean(props.loading), count: rows().length, term: search().trim() }),
    (state) => {
      clearTimeout(statusTimer);

      if (state.loading) {
        setStatusText("Loading rows…");

        return;
      }

      statusTimer = setTimeout(() => {
        if (state.count === 0) {
          setStatusText(state.term ? `No matches for ${state.term}` : "No rows to show");

          return;
        }

        setStatusText(`${state.count} ${state.count === 1 ? "row" : "rows"} shown`);
      }, 350);
    },
  );

  return (
    <div class="space-y-2.5">
      <div class="flex flex-wrap items-center gap-2">
        <div class="flex min-w-0 flex-1 items-center gap-1.5 sm:max-w-105">
          <div
            ref={(element) => {
              searchRef = element;
            }}
            class="relative min-w-0 flex-1"
          >
            <SearchIcon class="pointer-events-none absolute left-2.5 top-1/2 size-3.5 -translate-y-1/2" />
            <Input
              placeholder={props.searchPlaceholder ?? "Search…"}
              aria-label="Search table"
              value={search()}
              onInput={(e) => setSearch(e.currentTarget.value)}
              // Reserve room for the leading magnifier and the trailing shortcut
              // hint. The hint is hidden below sm, so its padding follows suit.
              class="h-7 w-full pl-8 sm:pr-12"
            />
            <Tooltip>
              <TooltipTrigger
                as="span"
                tabindex={0}
                aria-label="Search shortcuts"
                class="absolute right-1.5 top-1/2 hidden -translate-y-1/2 cursor-default sm:inline-flex"
              >
                <Kbd>{modKey()}F</Kbd>
              </TooltipTrigger>
              <TooltipContent>
                <p class="text-xs font-medium">Search this list</p>
                <p class="mt-0.5 text-xs">/ or {modKey()}F focuses the field. Escape clears it.</p>
              </TooltipContent>
            </Tooltip>
          </div>
          <Show when={search()}>
            <Button variant="ghost" size="xs" onClick={() => setSearch("")}>
              Clear
            </Button>
          </Show>
          {props.searchAdornment}
        </div>
        {props.inlineToolbar}
        <div class="ml-auto flex items-center gap-1.5">
          <Show when={props.isFetching && !props.loading}>
            <LoadingState label="Refreshing…" size={12} />
          </Show>
          <span class="text-xs tabular-nums text-muted-foreground">
            {props.total !== undefined
              ? `${props.rows?.length ?? 0} of ${props.total}`
              : rows().length === (props.rows?.length ?? 0)
                ? `${rows().length} ${rows().length === 1 ? "row" : "rows"}`
                : `${rows().length} of ${props.rows?.length ?? 0}`}
          </span>
          <Show when={props.onRefresh}>
            <Tooltip>
              <TooltipTrigger as="span" class="inline-flex">
                <Button
                  variant="ghost"
                  size="icon-sm"
                  aria-label="Refresh list"
                  disabled={props.loading || props.isFetching}
                  onClick={() => props.onRefresh?.()}
                >
                  <span
                    class={
                      props.isFetching
                        ? "inline-flex animate-spin motion-reduce:animate-none"
                        : "inline-flex"
                    }
                  >
                    <RefreshCw class="size-3.5" aria-hidden="true" />
                  </span>
                </Button>
              </TooltipTrigger>
              <TooltipContent>
                <p class="text-xs font-medium">Refresh list</p>
                <p class="mt-0.5 text-xs">
                  Also <Kbd>R</Kbd>.
                </p>
              </TooltipContent>
            </Tooltip>
          </Show>
          <Tooltip>
            <TooltipTrigger as="span" class="inline-flex">
              <DropdownMenu>
                <DropdownMenuTrigger aria-label="Choose visible columns">
                  <span class="inline-flex h-7 items-center gap-1.5 rounded-md px-2.5 text-xs font-medium text-muted-foreground hover:bg-hover hover:text-foreground">
                    <ChevronsUpDown class="size-3.5" />
                    <span class="hidden sm:inline">Columns</span>
                  </span>
                </DropdownMenuTrigger>
                <DropdownMenuContent class="w-52">
                  <For each={props.columns}>
                    {(column) => {
                      const lastVisible = () =>
                        isColumnVisible(column) && visibleColumns().length === 1;

                      return (
                        <DropdownMenuCheckboxItem
                          class="flex h-7 cursor-pointer items-center"
                          checked={isColumnVisible(column)}
                          closeOnSelect={false}
                          disabled={lastVisible()}
                          title={
                            lastVisible() ? "At least one column must stay visible" : undefined
                          }
                          onCheckedChange={(checked) => toggleColumn(column, checked)}
                        >
                          {column.header}
                        </DropdownMenuCheckboxItem>
                      );
                    }}
                  </For>
                  <DropdownMenuSeparator class="mx-1 my-1 h-px" />
                  <DropdownMenuItem
                    class="flex h-7 cursor-pointer items-center"
                    onSelect={resetColumns}
                  >
                    Reset columns
                  </DropdownMenuItem>
                  <DropdownMenuItem
                    class="flex h-7 cursor-pointer items-center"
                    onSelect={showAllColumns}
                  >
                    Show all
                  </DropdownMenuItem>
                </DropdownMenuContent>
              </DropdownMenu>
            </TooltipTrigger>
            <TooltipContent>
              <p class="text-xs font-medium">Columns and keyboard</p>
              <p class="mt-0.5 text-xs">
                Choose visible columns. In the table, ↑/↓ move between rows, Enter opens one and{" "}
                {modKey()}A selects the page.
              </p>
            </TooltipContent>
          </Tooltip>
        </div>
      </div>

      <p role="status" aria-live="polite" aria-atomic="true" class="sr-only">
        {statusText()}
      </p>

      {props.toolbar}

      <Show when={props.error}>
        <QueryError error={props.error} />
      </Show>
      <Show when={!props.error && props.loading}>
        <div class="overflow-hidden rounded-xl border border-border bg-card">
          <div class="space-y-px p-0">
            <For each={[0, 1, 2, 3, 4, 5]}>{() => <Skeleton class="h-10" />}</For>
          </div>
        </div>
      </Show>
      <Show
        when={hasTable()}
        fallback={
          !props.error && !props.loading ? (
            search().trim() ? (
              <EmptyState
                icon={<SearchIcon />}
                title={`No matches for “${search().trim()}”`}
                description="Try a different name or clear the search."
                action={
                  <Button variant="outline" size="sm" onClick={() => setSearch("")}>
                    Clear search
                  </Button>
                }
              />
            ) : (
              props.empty
            )
          ) : undefined
        }
      >
        <div class="relative" aria-busy={props.loading || props.isFetching ? "true" : undefined}>
          <div class="page-enter overflow-hidden rounded-2xl border border-border/80 bg-card shadow-card">
            <p class="border-b border-border px-3 py-1.5 text-xs text-muted-foreground sm:hidden">
              Swipe the table sideways to see more columns.
            </p>
            {/* oxlint-disable jsx-a11y/no-noninteractive-tabindex -- Overflow regions need keyboard scrolling access. */}
            {/* oxlint-disable jsx-a11y/no-noninteractive-element-interactions -- The scroll region resumes row navigation after wheel scrolling unmounts the focused row. */}
            <div
              ref={(element) => {
                viewportRef = element;
                setViewportHeight(element.clientHeight);
                setViewportWidth(element.clientWidth);
                setScrollTop(0);
                setScrollLeft(0);
                latestScrollTop = 0;
                latestScrollLeft = 0;
                viewportResizeObserver?.disconnect();

                if (typeof ResizeObserver !== "undefined") {
                  viewportResizeObserver = new ResizeObserver((entries) => {
                    const size = entries[0]?.contentRect;

                    if (size?.height) setViewportHeight(size.height);
                    if (size?.width) setViewportWidth(size.width);
                  });
                  viewportResizeObserver.observe(element);
                }
              }}
              role="region"
              aria-labelledby={captionId}
              tabindex={0}
              data-virtualized={virtualized() ? "true" : undefined}
              data-columns-virtualized={columnsVirtualized() ? "true" : undefined}
              style={
                virtualized()
                  ? ({
                      "--table-max-block": `min(65vh, ${TABLE_MAX_VIEWPORT_HEIGHT}px)`,
                    } as JSX.CSSProperties)
                  : undefined
              }
              class={cn(
                "max-h-(--table-max-block) overflow-x-auto outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring/40",
                virtualized() && "overflow-y-auto",
              )}
              onKeyDown={onViewportKeyDown}
              onPointerMove={(event) => {
                if (event.pointerType === "touch") return;
                pointerPosition = { x: event.clientX, y: event.clientY };
                queueRowHover();
              }}
              onPointerLeave={() => {
                pointerPosition = null;
                showRowHover(null);
              }}
              onScroll={(event) => {
                latestScrollTop = event.currentTarget.scrollTop;
                latestScrollLeft = event.currentTarget.scrollLeft;
                // Rows moving under a still pointer: re-pick the row now there,
                // like the browser's own :hover after a scroll.
                queueRowHover();

                if (scrollFrame !== undefined || typeof requestAnimationFrame === "undefined")
                  return;
                scrollFrame = requestAnimationFrame(() => {
                  scrollFrame = undefined;
                  preserveFocusForScroll(latestScrollTop);
                  setScrollTop(latestScrollTop);
                  setScrollLeft(latestScrollLeft);
                });
              }}
            >
              {/* The spacer cells carry the virtual width. A `w-full` table
                  stretches to its container and stops the scroll range at the
                  rendered columns, so a virtualised table sizes to its content
                  instead. Stretching it back to the pane would make the
                  measured column widths depend on the table width, and the
                  spacer/model feedback never settles. */}
              <div class={cn("relative", columnsVirtualized() ? "w-max" : "w-full")}>
                {/* Merged selection blocks and the one row highlight, behind
                    the table. Body rows ride above them so their text stays
                    crisp and the fills can slide under it. */}
                <div aria-hidden="true" class="pointer-events-none absolute inset-x-0 top-0 z-0">
                  <For each={selectionBlocks()}>
                    {(block) => (
                      <div
                        class="table-row-selection"
                        data-square-top={!block.roundTop ? "" : undefined}
                        data-square-bottom={!block.roundBottom ? "" : undefined}
                        style={{
                          "--row-selection-top": `${TABLE_HEADER_HEIGHT + block.top}px`,
                          "--row-selection-height": `${block.height}px`,
                        }}
                      />
                    )}
                  </For>
                  <div
                    ref={rowHoverLayerRef}
                    class="table-row-highlight"
                    data-visible={hoverVisible() ? "" : undefined}
                    data-snap={hoverSnap() ? "" : undefined}
                    style={{
                      "--row-highlight-top": `${hoveredRow()?.top ?? 0}px`,
                      "--row-highlight-height": `${hoveredRow()?.height ?? 0}px`,
                    }}
                  />
                </div>
                <table
                  ref={(element) => {
                    tableRef = element;
                  }}
                  class={cn(
                    "relative z-10 caption-bottom border-separate border-spacing-0 text-xs",
                    columnsVirtualized() ? "w-max table-fixed" : "w-full",
                  )}
                  data-first-row-highlighted={firstRowHighlighted() ? "" : undefined}
                  aria-rowcount={(props.total ?? rows().length) + 1}
                  aria-colcount={columnCount()}
                  onKeyDown={onTableKeyDown}
                  onFocusIn={onTableFocusIn}
                  onFocusOut={(event) => {
                    if (
                      !tableRef?.contains(
                        event.relatedTarget instanceof Node ? event.relatedTarget : null,
                      )
                    ) {
                      setTableFocused(false);
                      if (!pointerPosition) showRowHover(null);
                    }
                  }}
                >
                  <caption id={captionId} class="sr-only">
                    {props.caption ?? "Data table"}
                  </caption>
                  <thead class="sticky top-0 z-20 bg-card text-left">
                    <tr>
                      <Show when={selectable()}>
                        <th
                          scope="col"
                          aria-colindex={1}
                          class="h-8 w-10 border-b border-border pl-4 pr-0 transition-colors duration-100"
                        >
                          <Checkbox
                            class="size-3.5"
                            checked={
                              allSelected()
                                ? true
                                : selectedRows().length > 0
                                  ? "indeterminate"
                                  : false
                            }
                            onCheckedChange={toggleAll}
                            aria-label={
                              allMatching()
                                ? `Deselect all ${props.total ?? 0} matching rows`
                                : `Select all ${rows().length} rows on this page`
                            }
                          />
                        </th>
                      </Show>
                      <Show when={rowNumberColumn()}>
                        <th
                          scope="col"
                          aria-colindex={selectable() ? 2 : 1}
                          class="h-8 w-8 border-b border-border pl-2 pr-1 text-right align-middle text-xs font-medium text-subtle-foreground transition-colors duration-100"
                        >
                          <span class="sr-only">Row</span>
                          <span aria-hidden="true">#</span>
                        </th>
                      </Show>
                      <Show when={columnWindow().top > 0}>
                        <th
                          aria-hidden="true"
                          data-column-spacer="left"
                          style={{ "--col-width": `${columnWindow().top}px` }}
                          class="w-(--col-width) border-0 p-0"
                        />
                      </Show>
                      <For each={renderedColumns()}>
                        {(col, index) => {
                          const columnIndex = () => columnWindow().start + index();
                          const label = () => (
                            <span class="inline-flex items-center gap-1.5 whitespace-nowrap">
                              <Show when={col.icon}>
                                {(icon) => icon()({ class: "size-3 text-subtle-foreground" })}
                              </Show>
                              {col.header}
                            </span>
                          );

                          return (
                            <th
                              data-column-id={col.id}
                              scope="col"
                              aria-colindex={leadingColumnCount() + columnIndex() + 1}
                              aria-sort={
                                sort()?.id === sortColumnId(col)
                                  ? sort()!.dir === "asc"
                                    ? "ascending"
                                    : "descending"
                                  : undefined
                              }
                              style={
                                columnsVirtualized()
                                  ? { "--col-width": `${TABLE_COLUMN_WIDTH}px` }
                                  : undefined
                              }
                              class={cn(
                                "h-8 whitespace-nowrap border-b border-border px-3 text-left align-middle text-xs font-medium text-muted-foreground transition-colors duration-100",
                                columnsVirtualized() &&
                                  "w-(--col-width) overflow-hidden text-ellipsis",
                                col.class,
                              )}
                            >
                              <Show when={col.sort} fallback={label()}>
                                {(() => {
                                  const sorted = () => sort()?.id === sortColumnId(col);
                                  const ascending = () => sort()?.dir === "asc";

                                  return (
                                    <Button
                                      type="button"
                                      variant="ghost"
                                      class={cn(
                                        "-ml-1.5 h-6 gap-1 rounded-md px-1.5 text-xs font-medium text-muted-foreground hover:bg-transparent hover:text-foreground",
                                        sorted() && "text-foreground",
                                      )}
                                      onClick={() => toggleSort(sortColumnId(col))}
                                    >
                                      {label()}
                                      <Show
                                        when={sorted()}
                                        fallback={
                                          <ChevronsUpDown class="size-3" aria-hidden="true" />
                                        }
                                      >
                                        <ChevronDown
                                          class={cn("size-3", ascending() && "rotate-180")}
                                          aria-hidden="true"
                                        />
                                      </Show>
                                    </Button>
                                  );
                                })()}
                              </Show>
                            </th>
                          );
                        }}
                      </For>
                      <Show when={columnWindow().bottom > 0}>
                        <th
                          aria-hidden="true"
                          data-column-spacer="right"
                          style={{ "--col-width": `${columnWindow().bottom}px` }}
                          class="w-(--col-width) border-0 p-0"
                        />
                      </Show>
                    </tr>
                  </thead>
                  <tbody
                    class={cn(
                      "transition-opacity duration-150 ease-swift",
                      props.isFetching && "opacity-60",
                    )}
                  >
                    <Show when={renderWindow().top > 0}>
                      <tr
                        aria-hidden="true"
                        data-table-spacer="top"
                        style={{ "--row-height": `${renderWindow().top}px` }}
                        class="h-(--row-height) border-0 p-0"
                      >
                        <td colspan={renderedColumnCount()} class="border-0 p-0" />
                      </tr>
                    </Show>
                    <For each={renderedRows()}>
                      {(row, index) => {
                        const rowIndex = () => renderWindow().start + index();
                        const rowActive = () => hoverIndex() === rowIndex();
                        const rowSeparator = () => {
                          if (rowIndex() === 0) return "";

                          const previous = rows()[rowIndex() - 1];
                          const coveredByHover =
                            hoverIndex() !== null &&
                            (hoverIndex() === rowIndex() || hoverIndex() === rowIndex() - 1);
                          const coveredBySelection =
                            isSelected(row.id) || Boolean(previous && isSelected(previous.id));

                          return cn(
                            "border-t transition-colors duration-100 ease-swift",
                            coveredByHover || coveredBySelection
                              ? "border-transparent"
                              : "border-border",
                          );
                        };

                        return (
                          <tr
                            ref={createRowRef(row.id)}
                            data-row-id={row.id}
                            data-row-index={rowIndex()}
                            data-selected={isSelected(row.id) ? "" : undefined}
                            aria-rowindex={rowIndex() + 2}
                            tabindex={
                              props.rowHref ? (tabRowIndex() === rowIndex() ? 0 : -1) : undefined
                            }
                            onFocus={() => setActiveRow(rowIndex())}
                            onKeyDown={(event) => moveRow(event, rowIndex(), row)}
                            class={cn(
                              "relative h-10 text-muted-foreground outline-none transition-colors duration-100 ease-swift focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring/40",
                              props.rowHref && "cursor-pointer",
                              rowActive() && "is-active",
                            )}
                          >
                            <Show when={selectable()}>
                              <td
                                aria-colindex={1}
                                class={cn(
                                  "relative z-10 size-10 pl-4 pr-0 align-middle",
                                  rowSeparator(),
                                )}
                              >
                                <span class="table-row-checkbox inline-flex">
                                  <Checkbox
                                    class="size-3.5"
                                    checked={isSelected(row.id)}
                                    // The click/keydown capture the modifier because a
                                    // `change` event carries no shiftKey. Click fires
                                    // before change, and a Shift+Space activation produces
                                    // the same click.
                                    onClick={(event) => {
                                      rangeGesture = event.shiftKey;
                                    }}
                                    onKeyDown={(event) => {
                                      if (event.key === " " || event.key === "Enter")
                                        rangeGesture = event.shiftKey;
                                    }}
                                    onCheckedChange={(checked) => toggleRow(row, checked === true)}
                                    aria-label={`Select ${row.name ?? row.id} (Shift-click to select a range)`}
                                  />
                                </span>
                              </td>
                            </Show>
                            <Show when={rowNumberColumn()}>
                              <td
                                aria-colindex={selectable() ? 2 : 1}
                                class={cn(
                                  "h-10 w-8 select-none pl-2 pr-1 text-right align-middle text-xs tabular-nums text-subtle-foreground",
                                  rowSeparator(),
                                )}
                              >
                                {(props.rowNumberStart ?? 0) + rowIndex() + 1}
                              </td>
                            </Show>
                            <Show when={columnWindow().top > 0}>
                              <td
                                aria-hidden="true"
                                data-column-spacer="left"
                                style={{ "--col-width": `${columnWindow().top}px` }}
                                class="w-(--col-width) border-0 p-0"
                              />
                            </Show>
                            <For each={renderedColumns()}>
                              {(col, index) => (
                                <td
                                  aria-colindex={
                                    leadingColumnCount() + columnWindow().start + index() + 1
                                  }
                                  style={
                                    columnsVirtualized()
                                      ? { "--col-width": `${TABLE_COLUMN_WIDTH}px` }
                                      : undefined
                                  }
                                  class={cn(
                                    "h-10 whitespace-nowrap px-3 align-middle",
                                    columnsVirtualized() &&
                                      "w-(--col-width) overflow-hidden text-ellipsis",
                                    rowSeparator(),
                                    col.class,
                                  )}
                                >
                                  {col.cell(row)}
                                </td>
                              )}
                            </For>
                            <Show when={columnWindow().bottom > 0}>
                              <td
                                aria-hidden="true"
                                data-column-spacer="right"
                                style={{ "--col-width": `${columnWindow().bottom}px` }}
                                class="w-(--col-width) border-0 p-0"
                              />
                            </Show>
                          </tr>
                        );
                      }}
                    </For>
                    <Show when={renderWindow().bottom > 0}>
                      <tr
                        aria-hidden="true"
                        data-table-spacer="bottom"
                        style={{ "--row-height": `${renderWindow().bottom}px` }}
                        class="h-(--row-height) border-0 p-0"
                      >
                        <td colspan={renderedColumnCount()} class="border-0 p-0" />
                      </tr>
                    </Show>
                    <Show when={Boolean(props.onLoadMore) && props.hasMore !== false}>
                      <tr data-table-load-more>
                        <td colspan={renderedColumnCount()} class="border-t border-border p-0">
                          <div
                            ref={(element) => setLoadMoreSentinel(element)}
                            class="flex min-h-10 items-center justify-center px-3 py-1.5"
                          >
                            <Show
                              when={props.isLoadingMore}
                              fallback={
                                <Show
                                  when={props.loadMoreError}
                                  fallback={
                                    <Button
                                      variant="ghost"
                                      size="xs"
                                      disabled={props.isFetching}
                                      onClick={() => props.onLoadMore?.()}
                                    >
                                      Load more
                                    </Button>
                                  }
                                >
                                  <span class="flex items-center gap-2 text-xs text-muted-foreground">
                                    Couldn’t load more rows.
                                    <Button
                                      variant="ghost"
                                      size="xs"
                                      onClick={() => props.onLoadMore?.()}
                                    >
                                      Retry
                                    </Button>
                                  </span>
                                </Show>
                              }
                            >
                              <LoadingState label="Loading more rows…" size={12} />
                            </Show>
                          </div>
                        </td>
                      </tr>
                    </Show>
                  </tbody>
                </table>
              </div>
            </div>
            {/* oxlint-enable jsx-a11y/no-noninteractive-tabindex */}
            {/* oxlint-enable jsx-a11y/no-noninteractive-element-interactions */}
          </div>
          <span
            class="pointer-events-none absolute inset-y-0 right-0 w-10 rounded-r-2xl bg-gradient-to-l from-card to-transparent sm:hidden"
            aria-hidden="true"
          />
        </div>
      </Show>

      <Show when={selectable() && selectedCount() > 0 && props.actions}>
        <div
          role="group"
          aria-label="Bulk actions"
          class="fixed bottom-5 left-1/2 z-40 flex max-w-svw -translate-x-1/2 flex-wrap items-center justify-center gap-3 rounded-xl border border-border bg-card px-3.5 py-2 shadow-popover"
        >
          <span class="flex items-center gap-2 text-xs font-semibold tabular-nums">
            <span class="size-1.5 rounded-full bg-primary" aria-hidden="true" />
            {allMatching()
              ? `${props.total ?? selectedCount()} matching rows`
              : `${selectedCount()} selected`}
          </span>
          <span class="h-4 w-px bg-border" aria-hidden="true" />
          <Show when={showSelectAllMatching()}>
            <Button variant="link" size="sm" onClick={() => setAllMatching(true)}>
              Select all {props.total} matching this filter
            </Button>
          </Show>
          {props.actions?.(selectedRows(), clear, select, {
            allMatching: allMatching(),
            total: props.total ?? selectedRows().length,
            setAllMatching,
          })}
          <Button variant="ghost" size="xs" onClick={clear}>
            Clear
          </Button>
        </div>
      </Show>
    </div>
  );
}

/**
 * Read-only table. It keeps the local search and sort, but deliberately has no
 * checkbox column, bulk bar or server-query controls.
 */
export function MdmBaseTable<T extends { id: string; name?: string }>(props: MdmBaseTableProps<T>) {
  return <MdmTable<T> {...props} selectable={false} />;
}

/** Read-only table whose column visibility persists under `storageKey`. */
export function MdmPersistentColumnsTable<T extends { id: string; name?: string }>(
  props: MdmPersistentColumnsTableProps<T>,
) {
  return <MdmBaseTable<T> {...props} />;
}

/**
 * Table with checkboxes and an optional bulk action bar. Selection may be
 * uncontrolled, or controlled through `selectedIds`/`onSelectedChange` for
 * membership pickers.
 */
export function MdmSelectionTable<T extends { id: string; name?: string }>(
  props: MdmSelectionTableProps<T>,
) {
  return <MdmTable<T> {...props} />;
}

/**
 * Server-driven table: search, sort and paging are owned by the caller. The
 * selection group is optional so a read-only report and an infinite,
 * selectable list share this seam.
 */
export function MdmServerTable<T extends { id: string; name?: string }>(
  props: MdmServerTableProps<T>,
) {
  return <MdmTable<T> {...props} mode="server" />;
}
