// @vitest-environment happy-dom
import { render } from "@solidjs/web";
import type { JSX } from "@solidjs/web";
import { flush } from "solid-js";
import { afterEach, describe, expect, it } from "vitest";
import { recorder } from "../../../../../packages/config/testing/recorder.ts";
import CopyValue from "./copy-value";

let dispose: (() => void) | undefined;
let container: HTMLElement | undefined;
let previousClipboard: PropertyDescriptor | undefined;

const mount = (view: () => JSX.Element) => {
  container = document.createElement("div");
  document.body.append(container);
  dispose = render(view, container);
  flush();

  return container;
};

afterEach(() => {
  dispose?.();
  dispose = undefined;
  container?.remove();
  container = undefined;
  document.body.replaceChildren();

  if (previousClipboard) Object.defineProperty(navigator, "clipboard", previousClipboard);
  else Reflect.deleteProperty(navigator, "clipboard");
  previousClipboard = undefined;
});

describe("CopyValue", () => {
  it("copies the visible value and confirms in place", async () => {
    const writeText = recorder<[string], Promise<void>>(async () => undefined);

    previousClipboard = Object.getOwnPropertyDescriptor(navigator, "clipboard");
    Object.defineProperty(navigator, "clipboard", {
      configurable: true,
      value: { writeText },
    });

    const el = mount(() => <CopyValue value="Acme School Inc" label="tenant name" />);
    const button = el.querySelector("button")!;

    expect(button.textContent).toContain("Acme School Inc");
    expect(button.getAttribute("aria-label")).toBe("Copy tenant name Acme School Inc");

    button.click();
    await new Promise<void>((resolve) => {
      setTimeout(resolve, 0);
    });
    flush();

    expect(el.textContent).toContain("Copied");
    expect(writeText).toHaveBeenCalledWith("Acme School Inc");
  });
});
