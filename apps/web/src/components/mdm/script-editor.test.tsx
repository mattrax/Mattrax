// @vitest-environment happy-dom

import { render } from "@solidjs/web";
import { flush } from "solid-js";
import { afterEach, describe, expect, it } from "vitest";
import { installGlobals } from "../../../../../packages/config/testing/globals.ts";
import { ScriptEditor } from "./script-editor";
import { emptyScriptDraft } from "./script-editor";

let dispose: (() => void) | undefined;
let container: HTMLElement | undefined;
let restoreGlobals: (() => void) | undefined;

afterEach(() => {
  dispose?.();
  dispose = undefined;
  container?.remove();
  container = undefined;
  restoreGlobals?.();
  restoreGlobals = undefined;
  document.body.replaceChildren();
});

const renderEditor = () => {
  restoreGlobals = installGlobals({
    matchMedia: (): MediaQueryList => ({
      matches: false,
      media: "",
      onchange: null,
      addEventListener: () => {},
      removeEventListener: () => {},
      addListener: () => {},
      removeListener: () => {},
      dispatchEvent: () => true,
    }),
    ResizeObserver: class {
      observe() {}
      unobserve() {}
      disconnect() {}
    },
    requestAnimationFrame: (): number => 1,
    cancelAnimationFrame: (): void => {},
  });

  container = document.createElement("div");
  document.body.appendChild(container);
  dispose = render(
    () => (
      <ScriptEditor
        initial={{
          ...emptyScriptDraft(),
          name: "Rotate logs",
          environment: [{ name: "API_TOKEN", value: "secret", secret: true }],
        }}
        submitLabel="Save script"
        saving={false}
        onSubmit={() => {}}
      />
    ),
    container,
  );
  flush();
  return container;
};

const environmentSection = (el: HTMLElement) =>
  el.querySelector<HTMLElement>("section[aria-labelledby]");

describe("ScriptEditor environment", () => {
  it("renders the environment as a labelled section rather than a card in a card", () => {
    const el = renderEditor();
    const section = environmentSection(el);

    expect(section).not.toBeNull();
    expect(section!.querySelector("h3")?.textContent).toBe("Environment");
    expect(section!.querySelector('[data-slot="card"]')).toBeNull();
    // The editor itself no longer nests a Panel inside the page's Script panel.
    expect(el.querySelectorAll('[data-slot="card"]')).toHaveLength(0);
    expect(
      section!.querySelector<HTMLInputElement>('input[aria-label="Environment variable name"]')
        ?.value,
    ).toBe("API_TOKEN");
  });

  it("keeps add and remove behaviour for environment rows", () => {
    const el = renderEditor();
    const section = environmentSection(el)!;
    const rows = () => section.querySelectorAll('input[aria-label="Environment variable name"]');

    expect(rows()).toHaveLength(1);

    section.querySelector<HTMLButtonElement>("button")!.click();
    flush();
    expect(rows()).toHaveLength(2);

    const remove = [...section.querySelectorAll<HTMLButtonElement>("button")].find(
      (button) => button.textContent?.trim() === "Remove",
    )!;
    remove.click();
    flush();
    expect(rows()).toHaveLength(1);
  });
});
