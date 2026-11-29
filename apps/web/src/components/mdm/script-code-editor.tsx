import { createEffect, createSignal, onCleanup } from "solid-js";
import { cn } from "~/lib/utils";
import { resolvedTheme } from "~/lib/theme";
import type { ScriptLanguage } from "~/lib/script-editor-options";

const editorClass =
  "relative block w-full resize-y rounded-lg border border-input bg-transparent px-2.5 py-2 font-mono text-xs leading-relaxed outline-none transition-colors placeholder:text-muted-foreground focus-visible:border-ring focus-visible:ring-2 focus-visible:ring-ring/50";

const overlayClass =
  "pointer-events-none absolute inset-0 m-0 overflow-hidden rounded-lg border border-transparent px-2.5 py-2 font-mono text-xs leading-relaxed whitespace-pre-wrap break-words";

/**
 * Script body input with an optional highlighted overlay.
 *
 * The textarea stays the real control: it keeps the label, focus, selection,
 * spellcheck opt-out and native undo behaviour. The coloured copy sits behind
 * it and is hidden from assistive technology. The highlighter is imported only
 * after the field is focused, so opening a script does not download the
 * grammars until editing starts.
 */
export default function ScriptCodeEditor(props: {
  value: string;
  language: ScriptLanguage;
  disabled?: boolean;
  onInput: (value: string) => void;
}) {
  let overlay: HTMLPreElement | undefined;
  let textarea: HTMLTextAreaElement | undefined;

  const [requested, setRequested] = createSignal(false);
  const [highlight, setHighlight] = createSignal<{
    key: string;
    html: string;
  }>();

  const highlightKey = () => `${props.language}\u0000${resolvedTheme()}\u0000${props.value}`;
  const current = () => {
    const value = highlight();

    return value?.key === highlightKey() ? value : undefined;
  };

  createEffect(
    () => ({
      requested: requested(),
      code: props.value,
      language: props.language,
      theme: resolvedTheme(),
    }),
    ({ requested: ready, code, language, theme }) => {
      if (!ready) return;

      let cancelled = false;

      // Waiting for a short pause keeps a fast typist from running the grammar
      // over the whole body on every keystroke. Until the pass finishes the
      // overlay is hidden, so the textarea shows the current plain text.
      const timer = window.setTimeout(() => {
        void import("./script-highlighter")
          .then(({ highlightScript }) => highlightScript(code, language, theme))
          .then((html) => {
            if (!cancelled) setHighlight({ key: `${language}\u0000${theme}\u0000${code}`, html });
          })
          .catch(() => {
            // Highlighting is decorative. A grammar or engine failure leaves the
            // plain textarea usable rather than surfacing an editing error.
            if (!cancelled) setHighlight(undefined);
          });
      }, 50);

      onCleanup(() => {
        cancelled = true;
        window.clearTimeout(timer);
      });
    },
  );

  const syncScroll = () => {
    if (!overlay || !textarea) return;

    overlay.scrollTop = textarea.scrollTop;
    overlay.scrollLeft = textarea.scrollLeft;
  };

  return (
    <div class="relative">
      <pre
        ref={overlay}
        class={overlayClass}
        aria-hidden="true"
        // Shiki escapes the script text before adding the colour spans. The
        // overlay is hidden while the current text waits for a new pass, so a
        // keystroke never shows the previous body underneath the caret.
        innerHTML={current()?.html ?? ""}
      />
      <textarea
        ref={textarea}
        required
        rows={16}
        spellcheck={false}
        autocomplete="off"
        autocapitalize="off"
        autocorrect="off"
        class={cn(
          editorClass,
          current()
            ? "caret-foreground text-transparent selection:text-transparent"
            : "text-foreground",
        )}
        value={props.value}
        disabled={props.disabled}
        onFocus={() => setRequested(true)}
        onInput={(event) => {
          setRequested(true);
          props.onInput(event.currentTarget.value);
          syncScroll();
        }}
        onScroll={syncScroll}
      />
    </div>
  );
}
