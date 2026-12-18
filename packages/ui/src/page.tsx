import type { ComponentProps } from "@solidjs/web";
import { splitProps } from "./lib/solid";
import { cn } from "./lib/cn";
import { divSlot, slotElement } from "./lib/slot";
const PageHeader = divSlot("page-header", "flex flex-col gap-3 border-b border-border pb-5 sm:flex-row sm:items-end sm:justify-between");
const PageHeaderBody = divSlot(undefined, "min-w-0");
const PageActions = divSlot("page-actions", "flex shrink-0 flex-wrap items-center gap-2");
const PageBody = divSlot("page", "mx-auto flex w-full flex-col gap-5 px-5 py-5 sm:px-7 sm:py-6");
const PageTitle = slotElement("h1", "page-title", "min-w-0 max-w-full text-xl font-semibold leading-tight tracking-tight text-balance wrap-anywhere");
const PageDescription = slotElement("p", "page-description", "mt-1.5 max-w-2xl text-xs leading-5 text-muted-foreground");
function Page(props: ComponentProps<"div"> & { wide?: boolean }) {
  const [local, others] = splitProps(props, ["class", "wide"]);
  return <PageBody class={cn(local.wide ? "max-w-none" : "max-w-390", local.class)} {...others} />;
}
const trendArrow = { up: "↑", down: "↓", flat: "→" } as const;
function Stat(props: {
  label: string; value: string | number; hint?: string;
  trend?: { value: string; direction: "up" | "down" | "flat" }; class?: string;
}) {
  const [local] = splitProps(props, ["label", "value", "hint", "trend", "class"]);
  return (
    <div data-slot="stat" class={cn("min-w-0", local.class)}>
      <div class="text-xs font-semibold uppercase tracking-wider text-muted-foreground truncate">{local.label}</div>
      <div class="mt-1.5 flex flex-wrap items-baseline gap-x-2 gap-y-0.5">
        <span data-numeric class="text-lg font-semibold leading-none tracking-tight">{local.value}</span>
        {local.trend ? (
          <span class={cn("inline-flex items-center gap-0.5 text-xs font-medium",
            local.trend.direction === "up" && "text-success",
            local.trend.direction === "down" && "text-destructive",
            local.trend.direction === "flat" && "text-muted-foreground")}>
            {trendArrow[local.trend.direction]}{local.trend.value}
          </span>
        ) : null}
      </div>
      {local.hint ? <div class="mt-1 truncate text-xs text-muted-foreground">{local.hint}</div> : null}
    </div>
  );
}
export { Page, PageActions, PageDescription, PageHeader, PageHeaderBody, PageTitle, Stat };
