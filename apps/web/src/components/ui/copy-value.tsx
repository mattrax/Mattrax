import { Button } from "@mattrax/ui";
import { createSignal, onCleanup, Show } from "solid-js";
import { copyToClipboard } from "~/lib/clipboard";
import { cn } from "~/lib/utils";

/**
 * An inline value that copies itself when clicked, with a short confirmation
 * where the label was. The value stays visible as the button label so a typo
 * in the surrounding copy is obvious before anyone copies it.
 */
export default function CopyValue(props: {
  value: string;
  class?: string;
  /** Read by screen readers; defaults to "value". */
  label?: string;
}) {
  const [copied, setCopied] = createSignal(false);
  let reset: ReturnType<typeof setTimeout> | undefined;

  const copy = async () => {
    if (!(await copyToClipboard(props.value))) return;

    setCopied(true);
    if (reset) clearTimeout(reset);
    reset = setTimeout(() => setCopied(false), 2000);
  };

  onCleanup(() => {
    if (reset) clearTimeout(reset);
  });

  return (
    <Button
      type="button"
      variant="ghost"
      size="xs"
      onClick={(event: MouseEvent) => {
        event.preventDefault();
        event.stopPropagation();
        void copy();
      }}
      title={"Copy " + (props.label ?? "value")}
      aria-label={"Copy " + (props.label ?? "value") + " " + props.value}
      class={cn(
        "h-auto max-w-full gap-1.5 whitespace-normal rounded bg-surface px-1 py-0.5 font-mono text-xs text-foreground",
        props.class,
      )}
    >
      <span class="min-w-0 break-all">{props.value}</span>
      <Show when={copied()} fallback={<span class="shrink-0 text-muted-foreground">Copy</span>}>
        <span role="status" aria-live="polite" class="shrink-0 text-success">
          Copied
        </span>
      </Show>
    </Button>
  );
}
