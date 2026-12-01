import { createMemo, createSignal, For, Show } from "solid-js";
import type { JSX } from "@solidjs/web";
import { getTableRenderWindow } from "./table-render-window";

/**
 * A scrollable checkbox/select list that only mounts the visible rows.
 *
 * Assignment pickers read a tenant collection that can hold a whole fleet.
 * Rendering one DOM row per device made opening a picker build thousands of
 * nodes before the operator could act; the same row-window maths as the data
 * table keeps the node count bounded without changing the list's semantics.
 * Rows are fixed-height so offsets are cheap prefix sums rather than measured
 * geometry. Heights and offsets travel as CSS custom properties; the classes
 * consume them, so no layout value is hard-coded in a style attribute.
 */
export default function VirtualSelectionList<T>(props: {
  readonly items: ReadonlyArray<T>;
  readonly rowHeight?: number;
  readonly viewportHeight?: number;
  readonly empty?: JSX.Element;
  readonly children: (item: T) => JSX.Element;
}) {
  const [scrollTop, setScrollTop] = createSignal(0);
  const rowHeight = () => props.rowHeight ?? 36;
  const viewportHeight = () => props.viewportHeight ?? 256;
  const offsets = createMemo(() =>
    Array.from({ length: props.items.length + 1 }, (_, index) => index * rowHeight()),
  );
  const renderWindow = createMemo(() =>
    getTableRenderWindow({
      rowCount: props.items.length,
      offsets: offsets(),
      scrollTop: scrollTop(),
      viewportHeight: viewportHeight(),
      overscan: 4,
      maxRows: Math.max(1, Math.ceil(viewportHeight() / rowHeight()) + 8),
    }),
  );
  const rendered = createMemo(() => props.items.slice(renderWindow().start, renderWindow().end));

  return (
    <Show when={props.items.length > 0} fallback={props.empty}>
      <div
        class="max-h-(--selection-viewport) overflow-auto overscroll-contain"
        style={{ "--selection-viewport": `${viewportHeight()}px` }}
        onScroll={(event) => setScrollTop(event.currentTarget.scrollTop)}
      >
        <div
          class="relative h-(--selection-total)"
          style={{ "--selection-total": `${props.items.length * rowHeight()}px` }}
        >
          <div
            class="absolute inset-x-0 top-(--selection-top) divide-y divide-border/60"
            style={{ "--selection-top": `${renderWindow().top}px` }}
          >
            <For each={rendered()}>
              {(item) => (
                <div
                  class="flex h-(--selection-row) w-full items-stretch [&>*]:w-full"
                  style={{ "--selection-row": `${rowHeight()}px` }}
                >
                  {props.children(item)}
                </div>
              )}
            </For>
          </div>
        </div>
      </div>
    </Show>
  );
}
