// @vitest-environment happy-dom

import { render } from "@solidjs/web";
import { createSignal, flush } from "solid-js";
import { afterEach, describe, expect, it } from "vitest";
import { FilterBar, Input } from "@mattrax/ui";
import type { FilterCondition } from "@mattrax/ui";
import { recorder } from "../../../../../packages/config/testing/recorder.ts";

let dispose: (() => void) | undefined;

afterEach(() => {
  dispose?.();
  dispose = undefined;
  document.body.replaceChildren();
});

const fields = [
  {
    id: "status",
    label: "Status",
    kind: "select" as const,
    options: [{ value: "enrolled", label: "Enrolled" }],
  },
];

const chip: FilterCondition = { field: "status", operator: "is", values: ["enrolled"] };

describe("FilterBar advanced conditions", () => {
  const mount = (options: { count?: () => number; conditions?: FilterCondition[] } = {}) => {
    const onChange = recorder();
    const onClear = recorder();
    const [draft, setDraft] = createSignal("");
    const container = document.createElement("div");
    document.body.append(container);

    dispose = render(
      () => (
        <FilterBar
          fields={fields}
          conditions={options.conditions ?? []}
          onChange={onChange}
          advanced={{
            label: "Advanced query",
            description: "Match devices with all/any/none conditions.",
            activeCount: options.count?.() ?? 0,
            onClear,
            content: () => (
              <Input
                data-testid="advanced-text"
                aria-label="Query text"
                value={draft()}
                onInput={(event) => setDraft(event.currentTarget.value)}
              />
            ),
          }}
        />
      ),
      container,
    );
    flush();

    return { container, onChange, onClear, draft, setDraft };
  };

  const trigger = (container: HTMLElement) =>
    container.querySelector<HTMLButtonElement>("button[aria-label^='Filter']")!;

  const disclosure = () =>
    [...document.querySelectorAll("button")].find((button) =>
      button.textContent?.trim().startsWith("Advanced query"),
    )!;

  it("keeps one filter trigger and opens the advanced editor inside it", () => {
    const { container } = mount();

    expect(trigger(container)).not.toBeNull();
    expect(container.textContent).not.toContain("Advanced");

    trigger(container).click();
    flush();

    expect(disclosure()).toBeDefined();
    expect(document.querySelector('[data-testid="advanced-text"]')).toBeNull();

    disclosure().click();
    flush();

    expect(document.querySelector('[data-testid="advanced-text"]')).not.toBeNull();
    expect(document.body.textContent).toContain("Match devices with all/any/none conditions.");
  });

  it("keeps the editor mounted and its draft focused when the count changes", () => {
    const [count, setCount] = createSignal(0);
    const { container } = mount({ count });

    trigger(container).click();
    flush();
    disclosure().click();
    flush();

    const input = document.querySelector<HTMLInputElement>('[data-testid="advanced-text"]')!;
    input.value = "platform is apple";
    input.dispatchEvent(new Event("input", { bubbles: true }));
    input.focus();
    flush();

    setCount(2);
    flush();

    expect(document.querySelector('[data-testid="advanced-text"]')).toBe(input);
    expect(input.value).toBe("platform is apple");
    expect(document.activeElement).toBe(input);
  });

  it("shows the active advanced count and clears it from the panel", () => {
    const { container, onClear } = mount({ count: () => 2 });

    const button = trigger(container);
    expect(button.getAttribute("aria-label")).toBe(
      "Filter (including 2 advanced conditions)",
    );
    expect(button.textContent).toContain("2");

    button.click();
    flush();

    const clear = [...document.querySelectorAll("button")].find((candidate) =>
      candidate.textContent?.trim().toLowerCase().startsWith("clear advanced query"),
    )!;
    clear.click();

    expect(onClear.calls).toHaveLength(1);
  });

  it("keeps an advanced indicator in the compact trigger beside chips", () => {
    const { container } = mount({ count: () => 2, conditions: [chip] });

    const button = container.querySelector<HTMLButtonElement>("button[aria-label^='Add filter']")!;
    expect(button).not.toBeNull();
    expect(button.getAttribute("aria-label")).toContain("2 advanced conditions");
    expect(button.querySelector("[data-advanced-dot]")).not.toBeNull();
    expect(button.textContent?.trim()).toBe("");
  });
});
