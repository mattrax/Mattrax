import { createEffect, createMemo, createSignal, For, onCleanup, Show } from "solid-js";
import type { JSX } from "@solidjs/web";
import { getTableRenderWindow } from "./table-render-window";

/**
 * Row counts at or below this render every row. Virtualising a short list
 * would remove rows from the tab order for no measurable gain.
 */
export const VIRTUAL_SELECTION_THRESHOLD = 100;

const focusableSelector =
  "input, select, textarea, button, a[href], [role='checkbox'], [role='radio']";

/**
 * A scrollable checkbox/select list that only mounts the visible rows once the
 * list is large enough to matter.
 *
 * Assignment pickers read a tenant collection that can hold a whole fleet.
 * Rendering one DOM row per device made opening a picker build thousands of
 * nodes before the operator could act; the same row-window maths as the data
 * table keeps the node count bounded without changing the list's semantics.
 * Rows are fixed-height so offsets are cheap prefix sums rather than measured
 * geometry. Heights and offsets travel as CSS custom properties; the classes
 * consume them, so no layout value is hard-coded in a style attribute.
 *
 * Above the threshold the visible window is virtualised, so keyboard focus
 * roves: Arrow/Home/End move the active row and the window follows the focus
 * index, keeping every row reachable without mounting them all.
 */
export default function VirtualSelectionList<T>(props: {
  readonly items: ReadonlyArray<T>;
  readonly rowHeight?: number;
  readonly viewportHeight?: number;
  readonly virtualizeThreshold?: number;
  readonly empty?: JSX.Element;
  readonly children: (item: T) => JSX.Element;
}) {
  const [scrollTop, setScrollTop] = createSignal(0);
  const [activeIndex, setActiveIndex] = createSignal(0);
  let containerRef: HTMLDivElement | undefined;

  const items = createMemo(() => props.items);
  const rowHeight = () => props.rowHeight ?? 36;
  const viewportHeight = () => props.viewportHeight ?? 256;
  const virtualized = () =>
    items().length > (props.virtualizeThreshold ?? VIRTUAL_SELECTION_THRESHOLD);
  const offsets = createMemo(() =>
    Array.from({ length: items().length + 1 }, (_, index) => index * rowHeight()),
  );
  const renderWindow = createMemo(() =>
    virtualized()
      ? getTableRenderWindow({
          rowCount: items().length,
          offsets: offsets(),
          scrollTop: scrollTop(),
          viewportHeight: viewportHeight(),
          overscan: 4,
          maxRows: Math.max(1, Math.ceil(viewportHeight() / rowHeight()) + 8),
          focusIndex: activeIndex(),
        })
      : { start: 0, end: items().length, top: 0, bottom: 0 },
  );
  const rendered = createMemo(() => items().slice(renderWindow().start, renderWindow().end));
  // Reuse one entry object per item so For keeps the DOM node (and with it the
  // focused control) across window changes instead of recreating every row.
  const entries = new Map<T, { readonly item: T; readonly index: number }>();
  const renderedRows = createMemo(() => {
    const window = renderWindow();
    const visible = rendered();
    const present = new Set(visible);

    for (const item of entries.keys()) if (!present.has(item)) entries.delete(item);

    return visible.map((item, offset) => {
      const index = window.start + offset;
      const existing = entries.get(item);

      if (existing && existing.index === index) return existing;

      const entry = { item, index };
      entries.set(item, entry);

      return entry;
    });
  });

  /**
   * The row that owns the tab stop. A wheel or scrollbar scroll can move the
   * window away from activeIndex without focusing anything, so clamp into the
   * rendered range: otherwise every control would be tabIndex=-1 and Tab would
   * skip the list entirely.
   */
  const tabStopIndex = createMemo(() => {
    const window = renderWindow();

    if (!virtualized()) return activeIndex();

    return Math.min(Math.max(activeIndex(), window.start), Math.max(window.start, window.end - 1));
  });

  // Keep the roving tab stop inside the list. Only the active row's control is
  // tabbable, so Tab enters the list once rather than walking every row.
  createEffect(
    () => (virtualized() ? { rows: rendered(), active: tabStopIndex() } : undefined),
    (state) => {
      const root = containerRef;

      if (!state || !root) return;

      for (const row of root.querySelectorAll<HTMLElement>("[data-selection-index]")) {
        const rowIndex = Number(row.dataset.selectionIndex);

        for (const control of row.querySelectorAll<HTMLElement>(focusableSelector))
          control.tabIndex = rowIndex === state.active ? 0 : -1;
      }
    },
  );

  createEffect(
    () => items().length,
    (length) => {
      if (length === 0) setActiveIndex(0);
      else if (activeIndex() >= length) setActiveIndex(length - 1);
    },
  );

  /** Scroll the target index into the middle of the viewport, clamped. */
  const revealRow = (index: number) => {
    const container = containerRef;

    if (!container) return;

    const maxScroll = Math.max(0, items().length * rowHeight() - viewportHeight());
    const centered = index * rowHeight() - (viewportHeight() - rowHeight()) / 2;
    const next = Math.min(Math.max(centered, 0), maxScroll);

    container.scrollTop = next;
    setScrollTop(next);
  };

  const focusRow = (index: number) => {
    // Move the window first: a Home/End jump or an arrow past the current
    // window would otherwise focus a row that is not in the DOM.
    revealRow(index);
    // The window updates synchronously with the signal, but wait one microtask
    // so the For block has produced the new row before focusing it.
    queueMicrotask(() => {
      const row = containerRef?.querySelector<HTMLElement>(`[data-selection-index="${index}"]`);

      if (!row) return;
      const control = row.querySelector<HTMLElement>(focusableSelector);
      (control ?? row).focus();
    });
  };

  /** Pointer focus moves the roving tab stop to the row that was clicked. */
  const syncActiveFromFocus = (event: FocusEvent) => {
    if (!virtualized()) return;

    const row = (event.target as HTMLElement | null)?.closest<HTMLElement>(
      "[data-selection-index]",
    );
    const index = row ? Number(row.dataset.selectionIndex) : Number.NaN;

    if (Number.isInteger(index) && index !== activeIndex()) setActiveIndex(index);
  };

  const moveActive = (delta: number) => {
    const next = Math.min(Math.max(activeIndex() + delta, 0), items().length - 1);

    if (next === activeIndex()) return;
    setActiveIndex(next);
    focusRow(next);
  };

  const onKeyDown = (event: KeyboardEvent) => {
    if (!virtualized()) return;

    // A select owns its arrow keys for choosing an assignment; Tab and the
    // pointer remain the way past it.
    if ((event.target as HTMLElement).tagName === "SELECT") return;

    if (event.key === "ArrowDown") moveActive(1);
    else if (event.key === "ArrowUp") moveActive(-1);
    else if (event.key === "Home") {
      setActiveIndex(0);
      focusRow(0);
    } else if (event.key === "End") {
      const last = items().length - 1;
      setActiveIndex(last);
      focusRow(last);
    } else return;

    event.preventDefault();
  };

  // Native listeners on the scroll region keep the roving key handling off a
  // JSX handler: the container is a scroll region with native controls inside,
  // not a custom interactive widget.
  const attachContainer = (element: HTMLDivElement) => {
    if (containerRef && containerRef !== element)
      containerRef.removeEventListener("keydown", onKeyDown);

    containerRef = element;
    element.addEventListener("keydown", onKeyDown);
  };

  onCleanup(() => containerRef?.removeEventListener("keydown", onKeyDown));

  const row = (item: T, index: number) => (
    <div
      data-selection-index={index}
      tabindex={virtualized() ? "-1" : undefined}
      class="flex h-(--selection-row) w-full items-stretch [&>*]:w-full"
      style={{ "--selection-row": `${rowHeight()}px` }}
    >
      {props.children(item)}
    </div>
  );

  return (
    <Show when={items().length > 0} fallback={props.empty}>
      <Show
        when={virtualized()}
        fallback={
          <div
            data-virtual-selection="true"
            class="max-h-(--selection-viewport) overflow-auto overscroll-contain divide-y divide-border/60"
            style={{ "--selection-viewport": `${viewportHeight()}px` }}
          >
            <For each={items()}>{(item, index) => row(item, index())}</For>
          </div>
        }
      >
        <div
          ref={attachContainer}
          tabindex="-1"
          data-virtual-selection="true"
          class="max-h-(--selection-viewport) overflow-auto overscroll-contain"
          style={{ "--selection-viewport": `${viewportHeight()}px` }}
          onScroll={(event) => setScrollTop(event.currentTarget.scrollTop)}
          onFocusIn={syncActiveFromFocus}
        >
          <div
            class="relative h-(--selection-total)"
            style={{ "--selection-total": `${items().length * rowHeight()}px` }}
          >
            <div
              class="absolute inset-x-0 top-(--selection-top) divide-y divide-border/60"
              style={{ "--selection-top": `${renderWindow().top}px` }}
            >
              <For each={renderedRows()}>{(entry) => row(entry.item, entry.index)}</For>
            </div>
          </div>
        </div>
      </Show>
    </Show>
  );
}
