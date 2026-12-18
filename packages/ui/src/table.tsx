import type { ComponentProps } from "@solidjs/web";
import { splitProps } from "./lib/solid";
import { cn } from "./lib/cn";
import { slotElement } from "./lib/slot";
function Table(props: ComponentProps<"table"> & { containerClass?: string }) {
  const [local, others] = splitProps(props, ["class", "containerClass"]);
  return (
    <div data-slot="table-container" class={cn("relative w-full overflow-x-auto rounded-xl border border-border bg-card", local.containerClass)}>
      <table data-slot="table" class={cn("w-full caption-bottom border-collapse text-xs", local.class)} {...others} />
    </div>
  );
}
const TableHeader = slotElement("thead", undefined, "[&_tr]:border-b [&_tr]:border-border");
const TableBody = slotElement("tbody", undefined, "[&_tr:last-child]:border-0");
const TableRow = slotElement("tr", undefined, "border-b border-border transition-colors duration-100 hover:bg-hover data-selected:bg-hover");
const TableHead = slotElement("th", undefined, "text-xs font-semibold uppercase tracking-wider text-muted-foreground h-8 whitespace-nowrap px-3 text-left align-middle first:pl-4 last:pr-4");
const TableCell = slotElement("td", undefined, "h-9 whitespace-nowrap px-3 align-middle first:pl-4 last:pr-4");
const TableCaption = slotElement("caption", undefined, "mt-3 text-xs text-muted-foreground");
export { Table, TableBody, TableCaption, TableCell, TableHead, TableHeader, TableRow };
