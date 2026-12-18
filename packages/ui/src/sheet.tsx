import type { ComponentProps, JSX } from "@solidjs/web";
import { splitProps } from "./lib/solid";
import {
  Dialog as DialogPrimitive, DialogBackdrop, DialogClose, DialogContent as DialogContentPrimitive,
  DialogDescription, DialogTitle, DialogTrigger,
} from "@ui-sdk/solid/dialog";
import { cn } from "./lib/cn";
import { classed, divSlot } from "./lib/slot";
import { backdropClass, OverlayCloseButton } from "./dialog";
const Sheet = DialogPrimitive;
const SheetTrigger = DialogTrigger;
const SheetClose = DialogClose;
function SheetContent(props: ComponentProps<typeof DialogContentPrimitive> & {
  class?: string; children?: JSX.Element; showCloseButton?: boolean; side?: "right" | "left";
}) {
  const [local, others] = splitProps(props, ["class", "children", "showCloseButton", "side"]);
  return (
    <>
      <DialogBackdrop class={backdropClass} />
      <DialogContentPrimitive
        class={cn(
          "fixed inset-y-0 right-0 z-50 flex w-full max-w-md flex-col gap-5 overflow-y-auto border-l border-border bg-background p-5 shadow-panel outline-none",
          "transition-transform duration-200 ease-in-out data-[starting-style]:translate-x-full data-[ending-style]:translate-x-full", local.class)}
        {...others}>
        {local.children}
        {local.showCloseButton === false ? null : <OverlayCloseButton class="right-4 top-4" />}
      </DialogContentPrimitive>
    </>
  );
}
const SheetHeader = divSlot(undefined, "grid gap-1 pr-8");
const SheetFooter = divSlot(undefined, "mt-auto flex flex-wrap items-center justify-end gap-2 border-t border-border pt-4");
const SheetTitle = classed(DialogTitle, "text-sm font-semibold leading-6 tracking-tight");
const SheetDescription = classed(DialogDescription, "text-xs leading-5 text-muted-foreground");
export {
  Sheet, SheetClose, SheetContent, SheetDescription, SheetFooter, SheetHeader, SheetTitle, SheetTrigger,
};
