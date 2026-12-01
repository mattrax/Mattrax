// @vitest-environment happy-dom

import { render } from "@solidjs/web";
import { flush } from "solid-js";
import { afterEach, describe, expect, it } from "vitest";
import { NativeSelect } from "@mattrax/ui";

let dispose: (() => void) | undefined;
let container: HTMLElement | undefined;

afterEach(() => {
  dispose?.();
  dispose = undefined;
  container?.remove();
  container = undefined;
});

const renderSelect = (props: { class?: string } = {}) => {
  container = document.createElement("div");
  document.body.appendChild(container);
  dispose = render(
    () => (
      <NativeSelect class={props.class} aria-label="Test select" value="one">
        <option value="one">One</option>
        <option value="two">Two</option>
      </NativeSelect>
    ),
    container,
  );
  flush();

  return container;
};

describe("NativeSelect", () => {
  it("is a single native select styled like Input", () => {
    const el = renderSelect();
    const select = el.querySelector("select");

    expect(select).not.toBeNull();
    expect(select?.dataset.slot).toBe("native-select");
    expect(select?.className).toContain("h-8");
    expect(select?.className).toContain("text-xs");
    expect(select?.className).not.toContain("h-11");
    expect(select?.className).not.toContain("text-base");
    expect(select?.className).toContain("rounded-md");
    expect(select?.className).toContain("border-input");
    expect(select?.className).toContain("bg-card");
    expect(select?.className).toContain("shadow-card");
    expect(select?.className).toContain("focus-visible:ring-3");
    expect(select?.className).toContain("aria-invalid:border-destructive");
    expect(select?.className).toContain("aria-invalid:ring-destructive/15");
    // The control itself owns layout classes, with no wrapper that would keep
    // the old width when a settings form asks for an inline select.
    expect(el.firstElementChild).toBe(select);
  });

  it("keeps caller layout classes on the control", () => {
    const select = renderSelect({ class: "sm:w-auto" }).querySelector("select");

    expect(select?.className).toContain("sm:w-auto");
  });
});
