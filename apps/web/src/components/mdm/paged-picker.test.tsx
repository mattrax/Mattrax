// @vitest-environment happy-dom

import { render } from "@solidjs/web";
import { Button, Input } from "@mattrax/ui";
import { createRoot, createSignal, flush } from "solid-js";
import { afterEach, describe, expect, it, vi } from "vitest";
import PagedPicker, {
  createDebouncedSignal,
  createPickerOptionIndex,
  mergePickerOptions,
} from "./paged-picker";
import type { PickerOption } from "./paged-picker";

let dispose: (() => void) | undefined;

afterEach(() => {
  dispose?.();
  dispose = undefined;
  document.body.replaceChildren();
});

const option = (id: string, name = id): PickerOption => ({ id, name });

const mount = (nodes: () => void) => {
  const container = document.createElement("div");
  document.body.append(container);
  dispose = render(nodes as never, container);
  flush();

  return container;
};

describe("mergePickerOptions", () => {
  it("keeps assigned ids that are not on the current page, deduped", () => {
    const known = new Map([["device-9", option("device-9", "Off page")]]);
    const merged = mergePickerOptions(
      [option("device-1"), option("device-2"), option("device-2")],
      new Set(["device-2", "device-9", "device-missing"]),
      known,
    );

    expect(merged.map((row) => row.id)).toEqual([
      "device-missing",
      "device-9",
      "device-1",
      "device-2",
    ]);
    expect(merged[1]?.name).toBe("Off page");
    expect(merged[0]?.name).toBe("device-missing");
    expect(merged[0]?.pinned).toBe(true);
  });

  it("does not duplicate a selected row that is already on the page", () => {
    const merged = mergePickerOptions([option("device-1")], new Set(["device-1"]), new Map());

    expect(merged.map((row) => row.id)).toEqual(["device-1"]);
  });
});

describe("createDebouncedSignal", () => {
  it("keeps the initial value synchronous and delays later changes", async () => {
    vi.useFakeTimers();

    try {
      const [source, setSource] = createSignal("first");
      let dispose!: () => void;
      const value = createRoot((rootDispose) => {
        dispose = rootDispose;

        return createDebouncedSignal(source, 50);
      });

      expect(value()).toBe("first");

      setSource("second");
      flush();
      expect(value()).toBe("first");

      await vi.advanceTimersByTimeAsync(49);
      expect(value()).toBe("first");

      await vi.advanceTimersByTimeAsync(1);
      flush();
      expect(value()).toBe("second");

      dispose();
    } finally {
      vi.useRealTimers();
    }
  });
});

describe("PagedPicker", () => {
  it("renders the empty state and disables load-more when there is no next page", () => {
    const container = mount(() => (
      <PagedPicker
        options={[]}
        total={0}
        search=""
        onSearch={() => {}}
        label="Search devices"
        emptyIdle={<p data-testid="empty">No devices</p>}
        hasMore={false}
      >
        {() => null}
      </PagedPicker>
    ));

    expect(container.querySelector('[data-testid="empty"]')?.textContent).toBe("No devices");
    expect(
      [...container.querySelectorAll("button")].some(
        (button) => button.textContent === "Load more",
      ),
    ).toBe(false);
  });

  it("reports search input and loads the next page on request", () => {
    const calls: string[] = [];
    let loads = 0;

    const container = mount(() => (
      <PagedPicker
        options={[option("device-1", "Device 1")]}
        total={2}
        search=""
        onSearch={(value) => calls.push(value)}
        label="Search devices"
        hasMore
        onLoadMore={() => {
          loads += 1;
        }}
      >
        {(row) => <span>{row.name}</span>}
      </PagedPicker>
    ));

    const input = container.querySelector<HTMLInputElement>('input[aria-label="Search devices"]')!;

    input.value = "mac";
    input.dispatchEvent(new Event("input", { bubbles: true }));
    flush();
    expect(calls).toEqual(["mac"]);

    const loadMore = [...container.querySelectorAll("button")].find(
      (button) => button.textContent === "Load more",
    )!;

    loadMore.click();
    expect(loads).toBe(1);
  });

  it("keeps a selected row visible after paging replaces the page", () => {
    const [page, setPage] = createSignal([option("device-1", "Device 1")]);
    const [selected, setSelected] = createSignal(new Set(["device-1"]));
    const index = createPickerOptionIndex();

    index.remember([option("device-1", "Device 1")]);

    const container = mount(() => (
      <div>
        <Button
          data-testid="next-page"
          onClick={() => {
            setPage([option("device-2", "Device 2")]);
            index.remember([option("device-2", "Device 2")]);
          }}
        >
          Next page
        </Button>
        <PagedPicker
          options={mergePickerOptions(page(), selected(), index.known())}
          total={2}
          search=""
          onSearch={() => {}}
          label="Search devices"
        >
          {(row) => (
            <label>
              <Input
                type="checkbox"
                checked={selected().has(row.id)}
                onChange={() => {
                  const next = new Set(selected());

                  if (next.has(row.id)) next.delete(row.id);
                  else next.add(row.id);
                  setSelected(next);
                }}
              />
              {row.name}
            </label>
          )}
        </PagedPicker>
      </div>
    ));

    expect(container.textContent).toContain("Device 1");

    container.querySelector<HTMLButtonElement>('[data-testid="next-page"]')!.click();
    flush();

    // Device 1 is no longer in the page, but its assignment is still rendered
    // (and still checked) so it cannot be silently dropped on save.
    expect(container.textContent).toContain("Device 1");
    expect(container.textContent).toContain("Device 2");
    expect((container.querySelector("input[type=checkbox]") as HTMLInputElement).checked).toBe(
      true,
    );
    expect(selected().has("device-1")).toBe(true);
  });
});
