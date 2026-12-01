// @vitest-environment happy-dom

import { render } from "@solidjs/web";
import { flush } from "solid-js";
import { Input } from "@mattrax/ui";
import { afterEach, describe, expect, it } from "vitest";
import VirtualSelectionList, { VIRTUAL_SELECTION_THRESHOLD } from "./virtual-selection-list";

let dispose: (() => void) | undefined;

afterEach(() => {
  dispose?.();
  dispose = undefined;
  document.body.replaceChildren();
});

const items = (count: number) =>
  Array.from({ length: count }, (_, index) => ({ id: `device-${index}`, name: `Device ${index}` }));

const mount = (count: number, empty?: string) => {
  const container = document.createElement("div");
  document.body.append(container);

  dispose = render(
    () => (
      <VirtualSelectionList
        items={items(count)}
        empty={empty ? <p data-testid="empty">{empty}</p> : undefined}
      >
        {(item) => (
          <label>
            <Input type="checkbox" />
            {item.name}
          </label>
        )}
      </VirtualSelectionList>
    ),
    container,
  );
  flush();

  return container;
};

const renderedIndices = (container: HTMLElement) =>
  [...container.querySelectorAll<HTMLElement>("[data-selection-index]")].map((row) =>
    Number(row.dataset.selectionIndex),
  );

describe("VirtualSelectionList", () => {
  it("renders the empty fallback with no rows", () => {
    const container = mount(0, "No devices");

    expect(container.querySelector('[data-testid="empty"]')?.textContent).toBe("No devices");
    expect(renderedIndices(container)).toHaveLength(0);
  });

  it("keeps every row when the list is at or below the threshold", () => {
    const container = mount(VIRTUAL_SELECTION_THRESHOLD);
    const indices = renderedIndices(container);

    expect(indices).toHaveLength(VIRTUAL_SELECTION_THRESHOLD);
    expect(indices[0]).toBe(0);
    expect(indices.at(-1)).toBe(VIRTUAL_SELECTION_THRESHOLD - 1);
  });

  it("bounds the rendered window and follows scrolling", () => {
    const container = mount(VIRTUAL_SELECTION_THRESHOLD + 200);
    const initial = renderedIndices(container);

    expect(initial.length).toBeGreaterThan(0);
    expect(initial.length).toBeLessThan(VIRTUAL_SELECTION_THRESHOLD);
    expect(initial[0]).toBe(0);

    const scroller = container.querySelector<HTMLElement>("[data-virtual-selection]")!;
    scroller.scrollTop = 4_000;
    scroller.dispatchEvent(new Event("scroll"));
    flush();

    const scrolled = renderedIndices(container);

    expect(scrolled[0]).toBeGreaterThan(0);
    expect(scrolled.length).toBeLessThan(VIRTUAL_SELECTION_THRESHOLD);
    // The focus/overscan window still excludes the start of the list.
    expect(scrolled).not.toContain(0);
  });

  it("roves the tab stop and moves it with the arrow keys", async () => {
    const container = mount(VIRTUAL_SELECTION_THRESHOLD + 50);
    const controls = () => [
      ...container.querySelectorAll<HTMLInputElement>("input[type=checkbox]"),
    ];
    const activeControl = () => controls().find((control) => control.tabIndex === 0);

    flush();

    expect(
      activeControl()?.closest("[data-selection-index]")?.getAttribute("data-selection-index"),
    ).toBe("0");

    activeControl()!.focus();
    activeControl()!.dispatchEvent(
      new KeyboardEvent("keydown", { key: "ArrowDown", bubbles: true }),
    );
    await new Promise<void>((resolve) => {
      queueMicrotask(resolve);
    });
    flush();

    expect(
      activeControl()?.closest("[data-selection-index]")?.getAttribute("data-selection-index"),
    ).toBe("1");
    expect(document.activeElement).toBe(activeControl());
  });
});
