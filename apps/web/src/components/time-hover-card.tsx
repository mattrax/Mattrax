import type { JSX } from "@solidjs/web";
import { createSignal, createUniqueId, Show } from "solid-js";
import { HoverCard, HoverCardContent, HoverCardTrigger } from "@mattrax/ui";
import {
  formatDate,
  formatDeviceDate,
  formatIsoDate,
  relativeAge,
  relativeDuration,
} from "~/components/mdm/common";
import { cn } from "~/lib/utils";

function Fact(props: { label: string; mono?: boolean; children: JSX.Element }) {
  return (
    <div class="flex items-baseline gap-3">
      <dt class="label-caps w-11 shrink-0">{props.label}</dt>
      <dd
        class={cn(
          "min-w-0 flex-1 break-words text-xs leading-5 text-foreground/90",
          props.mono && "font-mono",
        )}
      >
        {props.children}
      </dd>
    </div>
  );
}

/** A timestamp can arrive as an ISO string, epoch milliseconds or a Date. */
export type TimeValue = string | number | Date | null | undefined;

/** How the timestamp itself reads; the card always carries the other forms. */
export type TimeDisplay = "relative" | "local" | "utc";

const toIso = (value: TimeValue): string | undefined => {
  if (value === null || value === undefined || value === "") return undefined;

  if (value instanceof Date) {
    return Number.isNaN(value.getTime()) ? undefined : value.toISOString();
  }

  if (typeof value === "number") {
    if (!Number.isFinite(value)) return undefined;

    const date = new Date(value);

    return Number.isNaN(date.getTime()) ? undefined : date.toISOString();
  }

  return value;
};

const displayValue = (value: string, display: TimeDisplay) => {
  switch (display) {
    case "local":
      return formatDate(value);
    case "utc":
      return formatDeviceDate(value);
    default:
      return relativeAge(value);
  }
};

/**
 * The card body. Kept separate from the popup so it can be read in tests
 * without opening a primitive that only mounts its content while visible.
 */
export function TimeCard(props: { value: TimeValue; label: string }) {
  const value = () => toIso(props.value) ?? "";

  return (
    <>
      <div class="border-b border-border px-3.5 py-2.5">
        <p class="label-caps">{props.label}</p>
        <p class="mt-0.5 text-sm font-medium">{relativeDuration(value())}</p>
      </div>
      <dl class="grid gap-1 px-3.5 py-2.5">
        <Fact label="Local">{formatDate(value())}</Fact>
        <Fact label="UTC">{formatDeviceDate(value())}</Fact>
        <Fact label="ISO" mono>
          {formatIsoDate(value())}
        </Fact>
      </dl>
    </>
  );
}

/**
 * The one timestamp primitive. It reads as an age, a local date or a UTC date
 * in place, and spells the same instant out in relative, local, UTC and ISO
 * forms on hover or keyboard focus. The trigger is a `<time>`, so the
 * machine-readable instant is always present. The card is supplemental: the
 * trigger's accessible name already carries all four forms, and the card never
 * takes focus.
 */
export default function TimeHoverCard(props: {
  value: TimeValue;
  /** What the timestamp records, such as "Updated". */
  label: string;
  /** How the trigger reads. Defaults to the relative age. */
  display?: TimeDisplay;
  /** Text for a missing value, such as "Never" or "Not reported". */
  fallback?: string;
  /**
   * Whether the trigger joins the tab order. Dense table cells turn this off;
   * the card is still available on hover.
   */
  focusable?: boolean;
  class?: string;
}) {
  const id = createUniqueId();
  const [open, setOpen] = createSignal(false);
  const value = () => toIso(props.value);
  const display = () => props.display ?? "relative";

  return (
    <Show when={value()} fallback={<span class={props.class}>{props.fallback ?? "—"}</span>}>
      {(iso) => (
        <HoverCard onOpenChange={setOpen}>
          <HoverCardTrigger
            as="time"
            datetime={iso()}
            id={id}
            tabindex={props.focusable === false ? -1 : 0}
            aria-describedby={open() ? `${id}-content` : undefined}
            aria-label={`${props.label}: ${relativeDuration(iso())}, ${formatDate(iso())}, UTC ${formatDeviceDate(iso())}, ISO ${formatIsoDate(iso())}`}
            class={cn(
              "block w-full cursor-default rounded-xs outline-none focus-visible:ring-2 focus-visible:ring-ring/40",
              props.class,
            )}
          >
            {displayValue(iso(), display())}
          </HoverCardTrigger>
          <HoverCardContent id={`${id}-content`} role="tooltip" align="start" class="w-72">
            <TimeCard value={iso()} label={props.label} />
          </HoverCardContent>
        </HoverCard>
      )}
    </Show>
  );
}
