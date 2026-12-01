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
 * geometry.
 */
export function VirtualSelectionList<T>(props: {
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
        class="overflow-auto overscroll-contain"
        style={{ "max-height": `${viewportHeight()}px` }}
        onScroll={(event) => setScrollTop(event.currentTarget.scrollTop)}
      >
        <div style={{ height: `${props.items.length * rowHeight()}px`, position: "relative" }}>
          <div
            class="absolute inset-x-0 divide-y divide-border/60"
            style={{ top: `${renderWindow().top}px` }}
          >
            <For each={rendered()}>
              {(item) => (
                <div
                  class="flex w-full items-stretch [&>*]:w-full"
                  style={{ height: `${rowHeight()}px` }}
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
