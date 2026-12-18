import type { ComponentProps, JSX } from "@solidjs/web";
import { HoverCard as HoverCardPrimitive, HoverCardContent as HoverCardContentPrimitive, HoverCardTrigger as HoverCardTriggerPrimitive } from "@ui-sdk/solid/hover-card";
import { cn } from "./lib/cn";
import { splitProps } from "./lib/solid";
type HoverCardProps = ComponentProps<typeof HoverCardPrimitive> & { children?: JSX.Element };
function HoverCard(props: HoverCardProps) { return <HoverCardPrimitive delay={400} closeDelay={120} {...props} />; }
type HoverCardTriggerProps = ComponentProps<typeof HoverCardTriggerPrimitive> & { as?: "a" | "span" | "time"; datetime?: string };
function HoverCardTrigger(props: HoverCardTriggerProps) {
  const [local, others] = splitProps(props, ["as"]);
  const render = local.as === "span" ? (partProps: Record<string, unknown>) => <span {...partProps} />
    : local.as === "time" ? (partProps: Record<string, unknown>) => <time {...partProps} /> : undefined;
  return <HoverCardTriggerPrimitive render={render} {...others} />;
}
type HoverCardContentProps = ComponentProps<typeof HoverCardContentPrimitive> & { class?: string; children?: JSX.Element };
function HoverCardContent(props: HoverCardContentProps) {
  const [local, others] = splitProps(props, ["class", "children"]);
  return (
    <HoverCardContentPrimitive sideOffset={8} collisionPadding={12} class={cn(
      // Reset table-cell whitespace so card copy wraps inside the card.
      "z-50 w-88 max-w-full overflow-hidden rounded-xl border border-border bg-popover text-popover-foreground whitespace-normal shadow-panel outline-none",
      "origin-(--ui-popup-transform-origin,top) transition duration-150 ease-out",
      "data-[starting-style]:-translate-y-1 data-[starting-style]:scale-95 data-[starting-style]:opacity-0",
      "data-[ending-style]:-translate-y-1 data-[ending-style]:scale-95 data-[ending-style]:opacity-0", local.class)} {...others}>
      {local.children}
    </HoverCardContentPrimitive>
  );
}
export { HoverCard, HoverCardContent, HoverCardTrigger };
