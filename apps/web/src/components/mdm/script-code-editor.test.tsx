// @vitest-environment happy-dom

import { render } from "@solidjs/web";
import { flush } from "solid-js";
import { afterEach, describe, expect, it, vi } from "vitest";
import ScriptCodeEditor from "./script-code-editor";
import type { ScriptHighlighterLoader } from "./script-code-editor";

let dispose: (() => void) | undefined;
let container: HTMLElement | undefined;

afterEach(() => {
  dispose?.();
  dispose = undefined;
  container?.remove();
  container = undefined;
  vi.useRealTimers();
  document.body.replaceChildren();
});

const renderEditor = (loadHighlighter?: ScriptHighlighterLoader) => {
  container = document.createElement("div");
  document.body.appendChild(container);
  dispose = render(
    () => (
      <ScriptCodeEditor
        value="echo $HOME"
        language="bash"
        onInput={() => {}}
        loadHighlighter={loadHighlighter}
      />
    ),
    container,
  );
  flush();
  return container;
};

describe("ScriptCodeEditor", () => {
  it("does not load the highlighter before the editor is focused", async () => {
    vi.useFakeTimers();
    let loads = 0;
    const el = renderEditor(() => {
      loads += 1;
      return Promise.resolve({ highlightScript: async () => "<span>echo</span>" });
    });

    await vi.advanceTimersByTimeAsync(200);
    expect(loads).toBe(0);

    el.querySelector("textarea")!.focus();
    flush();
    await vi.advanceTimersByTimeAsync(60);
    flush();

    expect(loads).toBe(1);
    expect(el.querySelector("pre")?.innerHTML).toContain("echo");
  });

  it("keeps the plain textarea when the highlighter import rejects", async () => {
    vi.useFakeTimers();
    const el = renderEditor(() => Promise.reject(new Error("offline")));
    const textarea = el.querySelector("textarea")!;

    textarea.focus();
    flush();
    await vi.advanceTimersByTimeAsync(60);
    await Promise.resolve();
    flush();

    expect(el.querySelector("pre")?.innerHTML).toBe("");
    expect(textarea.className).not.toContain("text-transparent");
    expect(textarea.value).toBe("echo $HOME");
  });
});
