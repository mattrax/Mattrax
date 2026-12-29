import { createSignal, For, onSettled, Show } from "solid-js";
import { cn } from "../lib/cn";

export type CodeInputProps = {
  /** Number of characters in a complete code. */
  length: number;
  /** The code without separators. */
  value: string;
  onValueChange: (value: string) => void;
  /** Called each time the code becomes complete. */
  onComplete?: (value: string) => void;
  /** `numeric` keeps digits; `alphanumeric` keeps letters and digits and uppercases them. */
  mode?: "numeric" | "alphanumeric";
  /** Draw a dash after every `groupSize` characters, such as 4 for `ABCD-EFGH`. */
  groupSize?: number;
  id?: string;
  name?: string;
  disabled?: boolean;
  invalid?: boolean;
  autofocus?: boolean;
  /** Defaults to `one-time-code` so the OS can offer codes from messages. */
  autocomplete?: string;
  enterKeyHint?: "done" | "go" | "next" | "send";
  ref?: (input: HTMLInputElement) => void;
  "aria-label"?: string;
  "aria-labelledby"?: string;
  "aria-describedby"?: string;
  class?: string;
};

/**
 * A one-time code field drawn as one box per character.
 *
 * A single transparent input sits over the boxes, so typing, pasting a whole
 * code with its separators, OS autofill and screen readers all see one
 * ordinary text field.
 */
export default function CodeInput(props: CodeInputProps) {
  const [focused, setFocused] = createSignal(false);
  let input: HTMLInputElement | undefined;
  // The autofocus attribute does nothing for fields added after page load.
  onSettled(() => {
    if (props.autofocus) input?.focus();
  });
  const slots = () => Array.from({ length: props.length }, (_, index) => index);
  const active = () => Math.min(props.value.length, props.length - 1);

  const clean = (raw: string) => {
    const kept =
      props.mode === "alphanumeric"
        ? raw.toUpperCase().replaceAll(/[^A-Z0-9]/g, "")
        : raw.replaceAll(/\D/g, "");
    return kept.slice(0, props.length);
  };

  // Typing and deleting always happen at the end, like the boxes suggest.
  const moveCaretToEnd = (input: HTMLInputElement) => {
    const end = input.value.length;
    if (input.selectionStart !== end || input.selectionEnd !== end) input.setSelectionRange(end, end);
  };

  const separatorAfter = (index: number) =>
    props.groupSize !== undefined &&
    (index + 1) % props.groupSize === 0 &&
    index + 1 < props.length;

  return (
    <div
      data-slot="code-input"
      class={cn(
        "relative flex w-full max-w-full items-center justify-center gap-1.5",
        props.disabled && "opacity-50",
        props.class,
      )}
    >
      <For each={slots()}>
        {(index) => (
          <>
            <div
              aria-hidden="true"
              data-active={focused() && index === active() ? "" : undefined}
              data-filled={props.value[index] ? "" : undefined}
              class={cn(
                "flex h-11 min-w-0 flex-1 basis-0 max-w-10 items-center justify-center rounded-md border border-input bg-card font-mono text-lg font-medium text-foreground shadow-card transition duration-150 forced-colors:border-[CanvasText]",
                "data-active:border-ring data-active:ring-3 data-active:ring-ring/20",
                props.invalid &&
                  "border-destructive data-active:border-destructive data-active:ring-destructive/15",
              )}
            >
              <Show
                when={props.value[index]}
                fallback={
                  <Show when={focused() && index === active()}>
                    <span class="h-5 w-px animate-pulse bg-foreground" />
                  </Show>
                }
              >
                {(character) => character()}
              </Show>
            </div>
            <Show when={separatorAfter(index)}>
              <span aria-hidden="true" class="mx-0.5 h-px w-2 shrink-0 bg-border-strong" />
            </Show>
          </>
        )}
      </For>
      <input
        ref={(element) => {
          input = element;
          props.ref?.(element);
        }}
        id={props.id}
        name={props.name}
        type="text"
        inputmode={props.mode === "alphanumeric" ? "text" : "numeric"}
        autocomplete={props.autocomplete ?? "one-time-code"}
        autocapitalize={props.mode === "alphanumeric" ? "characters" : "off"}
        autocorrect="off"
        enterkeyhint={props.enterKeyHint}
        pattern={props.mode === "alphanumeric" ? String.raw`[A-Za-z0-9\-]*` : "[0-9]*"}
        spellcheck={false}
        disabled={props.disabled}
        required
        aria-invalid={props.invalid ? "true" : undefined}
        aria-label={props["aria-label"]}
        aria-labelledby={props["aria-labelledby"]}
        aria-describedby={props["aria-describedby"]}
        value={props.value}
        data-1p-ignore=""
        data-lpignore="true"
        data-bwignore="true"
        data-form-type="other"
        class="absolute inset-0 h-full w-full cursor-text bg-transparent text-base text-transparent caret-transparent outline-none selection:bg-transparent disabled:cursor-not-allowed"
        onFocus={(event) => {
          setFocused(true);
          moveCaretToEnd(event.currentTarget);
        }}
        onBlur={() => setFocused(false)}
        onSelect={(event) => moveCaretToEnd(event.currentTarget)}
        onInput={(event) => {
          const input = event.currentTarget;
          const next = clean(input.value);
          if (input.value !== next) input.value = next;
          if (next === props.value) return;
          props.onValueChange(next);
          if (next.length === props.length) props.onComplete?.(next);
        }}
      />
    </div>
  );
}