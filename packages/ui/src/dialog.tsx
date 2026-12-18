import type { ComponentProps, JSX } from "@solidjs/web";
import { splitProps } from "./lib/solid";
import {
  Dialog as DialogPrimitive, DialogBackdrop, DialogClose,
  DialogContent as DialogContentPrimitive, DialogDescription, DialogTitle, DialogTrigger,
} from "@ui-sdk/solid/dialog";
import { cn } from "./lib/cn";
import { divSlot, classed } from "./lib/slot";
import { X } from "./icons";
type DialogProps = ComponentProps<typeof DialogPrimitive> & { children?: JSX.Element };
function Dialog(props: DialogProps) { return <DialogPrimitive {...props} />; }
const closeButtonClass = "absolute flex size-7 items-center justify-center rounded-md text-muted-foreground outline-none transition-colors hover:bg-hover hover:text-foreground focus-visible:ring-3 focus-visible:ring-ring/30";
const backdropClass = "fixed inset-0 z-50 bg-scrim backdrop-blur-xs transition-opacity duration-150 ease-out data-[starting-style]:opacity-0 data-[ending-style]:opacity-0";
function OverlayCloseButton(props: ComponentProps<typeof DialogClose> & { class?: string }) {
  const [local, others] = splitProps(props, ["class"]);
  return (
    <DialogClose aria-label="Close" class={cn(closeButtonClass, local.class)} {...others}>
      <X class="size-4" />
    </DialogClose>
  );
}
function DialogContent(props: ComponentProps<typeof DialogContentPrimitive> & { class?: string; children?: JSX.Element; showCloseButton?: boolean }) {
  const [local, others] = splitProps(props, ["class", "children", "showCloseButton"]);
  return (
    <>
      <DialogBackdrop data-slot="dialog-backdrop" class={backdropClass} />
      <DialogContentPrimitive data-slot="dialog-content"
        class={cn(
          "fixed left-1/2 top-1/2 z-50 flex max-h-dvh w-full max-w-lg -translate-x-1/2 -translate-y-1/2 flex-col gap-4",
          "overflow-y-auto rounded-xl border border-border bg-popover p-5 text-popover-foreground shadow-panel outline-none",
          "transition duration-200 ease-out",
          "data-[starting-style]:scale-95 data-[starting-style]:opacity-0 data-[ending-style]:scale-95 data-[ending-style]:opacity-0",
          local.class)} {...others}>
        {local.children}
        {local.showCloseButton === false ? null : <OverlayCloseButton class="right-3 top-3" />}
      </DialogContentPrimitive>
    </>
  );
}
const DialogHeader = divSlot(undefined, "grid gap-1 pr-6");
const DialogFooter = divSlot(undefined, "-mx-5 -mb-5 mt-1 flex flex-wrap items-center justify-end gap-2 rounded-b-xl border-t border-border bg-surface px-5 py-3");
const DialogTitleText = classed(DialogTitle, "text-sm font-semibold leading-6 tracking-tight");
const DialogDescriptionText = classed(DialogDescription, "text-xs leading-5 text-muted-foreground");
export {
  Dialog, DialogClose, DialogContent, DialogDescriptionText as DialogDescription, DialogFooter, DialogHeader,
  DialogTitleText as DialogTitle, DialogTrigger, closeButtonClass, backdropClass, OverlayCloseButton,
};
