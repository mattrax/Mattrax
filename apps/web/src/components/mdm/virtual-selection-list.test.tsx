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

const controls = (container: HTMLElement) => [
  ...container.querySelectorAll<HTMLInputElement>("input[type=checkbox]"),
];

const controlIndex = (control: HTMLElement | undefined) => {
  const row = control?.closest<HTMLElement>("[data-selection-index]");

  return row ? Number(row.dataset.selectionIndex) : Number.NaN;
};

const activeControl = (container: HTMLElement) =>
  controls(container).find((control) => control.tabIndex === 0);

const scrollTo = (container: HTMLElement, top: number) => {
  const scroller = container.querySelector<HTMLElement>("[data-virtual-selection]")!;

  scroller.scrollTop = top;
  scroller.dispatchEvent(new Event("scroll"));
  flush();
};

const settle = async () => {
  await new Promise<void>((resolve) => {
    queueMicrotask(resolve);
  });
  flush();
};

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

    flush();

    expect(controlIndex(activeControl(container))).toBe(0);

    activeControl(container)!.focus();
    activeControl(container)!.dispatchEvent(
      new KeyboardEvent("keydown", { key: "ArrowDown", bubbles: true }),
    );
    await settle();

    expect(controlIndex(activeControl(container))).toBe(1);
    expect(document.activeElement).toBe(activeControl(container));
  });

  it("keeps Home and End reachable from a scrolled position", async () => {
    const container = mount(VIRTUAL_SELECTION_THRESHOLD + 200);

    scrollTo(container, 4_000);

    const scrolledControl = controls(container)[0]!;

    scrolledControl.focus();
    await settle();

    scrolledControl.dispatchEvent(new KeyboardEvent("keydown", { key: "End", bubbles: true }));
    await settle();

    expect(controlIndex(activeControl(container))).toBe(VIRTUAL_SELECTION_THRESHOLD + 199);
    expect(document.activeElement).toBe(activeControl(container));

    activeControl(container)!.dispatchEvent(
      new KeyboardEvent("keydown", { key: "Home", bubbles: true }),
    );
    await settle();

    expect(controlIndex(activeControl(container))).toBe(0);
    expect(document.activeElement).toBe(activeControl(container));
  });

  it("moves past the rendered window edge with one arrow press", async () => {
    const container = mount(VIRTUAL_SELECTION_THRESHOLD + 200);

    scrollTo(container, 4_000);

    const lastIndex = renderedIndices(container).at(-1)!;
    const lastControl = controls(container).at(-1)!;

    lastControl.focus();
    await settle();

    expect(controlIndex(activeControl(container))).toBe(lastIndex);

    lastControl.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowDown", bubbles: true }));
    await settle();

    expect(controlIndex(activeControl(container))).toBe(lastIndex + 1);
    expect(document.activeElement).toBe(activeControl(container));
  });

  it("keeps exactly one tab stop after a pointer scroll without focus", () => {
    const container = mount(VIRTUAL_SELECTION_THRESHOLD + 200);

    // No control is focused: wheel/scrollbar scrolling moves the window away
    // from activeIndex (still 0). The tab stop must follow the window.
    scrollTo(container, 4_000);

    const tabStops = controls(container).filter((control) => control.tabIndex === 0);

    expect(tabStops).toHaveLength(1);
    expect(controlIndex(tabStops[0])).toBe(renderedIndices(container)[0]);
  });

  it("moves the roving tab stop to a pointer-focused row after scrolling", async () => {
    const container = mount(VIRTUAL_SELECTION_THRESHOLD + 200);

    scrollTo(container, 4_000);

    const target = controls(container)[2]!;
    const targetIndex = controlIndex(target);

    target.focus();
    await settle();

    const tabStops = controls(container).filter((control) => control.tabIndex === 0);

    expect(tabStops).toHaveLength(1);
    expect(controlIndex(tabStops[0])).toBe(targetIndex);
    expect(document.activeElement).toBe(target);
  });
});
