import type { ComponentProps, JSX } from "@solidjs/web";
import { Show } from "solid-js";
import { splitProps } from "./lib/solid";
import { cn } from "./lib/cn";
import { slotElement } from "./lib/slot";
const Kbd = slotElement("kbd", "kbd", "inline-flex h-5 min-w-5 items-center justify-center rounded-sm border border-border bg-surface px-1 font-sans text-xs font-semibold leading-none text-muted-foreground shadow-card");
const Skeleton = slotElement("div", "skeleton", "animate-pulse bg-muted rounded-md", { "aria-hidden": "true" });
function Separator(props: Omit<ComponentProps<"div">, "style"> & { orientation?: "horizontal" | "vertical" }) {
  const [local, others] = splitProps(props, ["class", "orientation"]);
  return (
    <div data-slot="separator" role="separator" aria-orientation={local.orientation ?? "horizontal"}
      class={cn("shrink-0 bg-border", local.orientation === "vertical" ? "h-full w-px" : "h-px w-full", local.class)} {...others} />
  );
}
function Avatar(props: Omit<ComponentProps<"span">, "style"> & { size?: "sm" | "default" | "lg" }) {
  const [local, others] = splitProps(props, ["class", "size"]);
  return (
    <span data-slot="avatar" data-size={local.size ?? "default"}
      class={cn("inline-flex size-7 shrink-0 items-center justify-center overflow-hidden rounded-full bg-hover text-xs font-semibold text-muted-foreground ring-1 ring-inset ring-border data-[size=sm]:size-5 data-[size=sm]:text-xs data-[size=lg]:size-9 data-[size=lg]:text-xs", local.class)} {...others} />
  );
}
function IdentityRow(props: Omit<ComponentProps<"span">, "style" | "children"> & {
  media: JSX.Element; label: JSX.Element; subtitle?: JSX.Element; trailing?: JSX.Element; labelClass?: string;
}) {
  const [local, others] = splitProps(props, ["class", "media", "label", "subtitle", "trailing", "labelClass"]);
  return (
    <span data-slot="identity-row" class={cn("flex min-w-0 items-center gap-2.5", local.class)} {...others}>
      {local.media}
      <span class="min-w-0 flex-1">
        <span class={cn("block truncate text-xs font-medium leading-4 text-foreground", local.labelClass)}>{local.label}</span>
        <Show when={local.subtitle}><span class="mt-0.5 block truncate text-xs leading-4 text-muted-foreground">{local.subtitle}</span></Show>
      </span>
      {local.trailing}
    </span>
  );
}
export { Avatar, IdentityRow, Kbd, Separator, Skeleton };
