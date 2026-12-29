import { createMemo, Show } from "solid-js";
import { cn } from "@mattrax/ui";
import { qrPath } from "~/lib/ui/qr";

/** An inline SVG so it prints and screenshots correctly and inherits the card's sizing. */
export default function QrCode(props: {
  value: string;
  label?: string;
  class?: string;
  size?: number;
}) {
  const qr = createMemo(() => (props.value ? qrPath(props.value) : null));

  return (
    <Show when={qr()}>
      {(code) => (
        <svg
          xmlns="http://www.w3.org/2000/svg"
          viewBox={`0 0 ${code().size} ${code().size}`}
          width={props.size ?? 176}
          height={props.size ?? 176}
          role="img"
          aria-label={props.label ?? "Enrollment QR code"}
          {...{ "shape-rendering": "crispEdges" }}
          class={cn("block h-auto max-w-full", props.class)}
        >
          <rect width={code().size} height={code().size} fill="var(--qr-background)" />
          <path d={code().path} fill="var(--qr-foreground)" />
        </svg>
      )}
    </Show>
  );
}
