import type { JSX } from "@solidjs/web";
import { createSignal, createUniqueId } from "solid-js";
import { HoverCard, HoverCardContent, HoverCardTrigger } from "@mattrax/ui";
import { formatDate, formatDateUtc, formatIsoDate, relativeTime } from "~/components/mdm/common";
import { cn } from "~/lib/utils";

function Fact(props: { label: string; mono?: boolean; children: JSX.Element }) {
  return (
    <div class="flex items-baseline gap-3">
      <dt class="label-caps w-11 shrink-0">{props.label}</dt>
      <dd
        class={cn(
          "min-w-0 flex-1 truncate text-xs leading-5 text-foreground/90",
          props.mono && "font-mono",
        )}
      >
        {props.children}
      </dd>
    </div>
  );
}

/**
 * The card body. Kept separate from the popup so it can be read in tests
 * without opening a primitive that only mounts its content while visible.
 */
export function TimeCard(props: { value: string; label: string }) {
  return (
    <>
      <div class="border-b border-border px-3.5 py-2.5">
        <p class="label-caps">{props.label}</p>
        <p class="mt-0.5 text-sm font-medium">{relativeTime(props.value)}</p>
      </div>
      <dl class="grid gap-1 px-3.5 py-2.5">
        <Fact label="Local">{formatDate(props.value)}</Fact>
        <Fact label="UTC">{formatDateUtc(props.value)}</Fact>
        <Fact label="ISO" mono>
          {formatIsoDate(props.value)}
        </Fact>
      </dl>
    </>
  );
}

/**
 * A timestamp that reads as relative time in place, and spells the same
 * instant out in local, UTC and ISO forms on hover or keyboard focus. The
 * card is supplemental: the trigger's accessible name already carries the
 * relative and local absolute time, and the card never takes focus.
 */
export default function TimeHoverCard(props: {
  value: string;
  /** What the timestamp records, such as "Updated". */
  label: string;
  class?: string;
}) {
  const id = createUniqueId();
  const [open, setOpen] = createSignal(false);

  return (
    <HoverCard onOpenChange={setOpen}>
      <HoverCardTrigger
        as="span"
        id={id}
        tabindex={0}
        aria-describedby={open() ? `${id}-content` : undefined}
        aria-label={`${props.label}: ${relativeTime(props.value)}, ${formatDate(props.value)}`}
        class={cn(
          "cursor-default rounded-xs outline-none focus-visible:ring-2 focus-visible:ring-ring/40",
          props.class,
        )}
      >
        {relativeTime(props.value)}
      </HoverCardTrigger>
      <HoverCardContent id={`${id}-content`} role="tooltip" align="start" class="w-72">
        <TimeCard value={props.value} label={props.label} />
      </HoverCardContent>
    </HoverCard>
  );
}
