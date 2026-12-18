import type { ComponentProps } from "@solidjs/web";
import { splitProps } from "./lib/solid";
import { cn } from "./lib/cn";
import { divSlot } from "./lib/slot";
function Card(props: ComponentProps<"div"> & { interactive?: boolean }) {
  const [local, others] = splitProps(props, ["class", "interactive"]);
  return (
    <div
      data-slot="card"
      data-interactive={local.interactive ? "" : undefined}
      class={cn(
        "flex flex-col rounded-xl border border-border bg-card text-card-foreground shadow-card",
        "data-interactive:cursor-pointer data-interactive:transition data-interactive:duration-150 data-interactive:ease-out data-interactive:hover:border-border-strong data-interactive:hover:shadow-popover data-interactive:active:scale-100",
        local.class,
      )}
      {...others}
    />
  );
}
const CardHeader = divSlot("card-header", "grid auto-rows-min items-start gap-0.5 px-4 pt-4 has-data-[slot=card-action]:grid-cols-2");
const CardTitle = divSlot("card-title", "text-xs font-semibold leading-5 tracking-normal");
const CardDescription = divSlot("card-description", "text-xs leading-5 text-muted-foreground");
const CardAction = divSlot("card-action", "col-start-2 row-span-2 row-start-1 self-start justify-self-end");
const CardContent = divSlot("card-content", "px-4 py-4");
const CardFooter = divSlot("card-footer", "flex items-center gap-2 px-4 pb-4");
const CardLabel = divSlot("card-label", "text-xs font-semibold uppercase tracking-wider text-muted-foreground flex items-center gap-1.5");
export { Card, CardAction, CardContent, CardDescription, CardFooter, CardHeader, CardLabel, CardTitle };
