import { createEffect, createSignal } from "solid-js";
import type { JSX } from "@solidjs/web";
import { Button } from "@mattrax/ui";
import { ErrorText } from "~/components/mdm/common";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
  Input,
} from "@mattrax/ui";

/**
 * Shared destructive confirmation. Native `window.confirm` is blocking,
 * unbranded, and suppressed in some embedded webviews, so every irreversible
 * action uses the same dialog and wording.
 */
export default function ConfirmDialog(props: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  title: string;
  description: JSX.Element;
  confirmLabel?: string;
  cancelLabel?: string;
  destructive?: boolean;
  pending?: boolean;
  /** Failure from the confirmed action, shown without closing the dialog. */
  error?: unknown;
  /**
   * Require the operator to type this exact value (typically the resource
   * name) before the destructive action is enabled.
   */
  requireText?: string;
  onConfirm: () => void;
}) {
  const [typed, setTyped] = createSignal("");
  const matches = () => props.requireText === undefined || typed().trim() === props.requireText;

  createEffect(
    () => props.open,
    (open) => {
      if (open) setTyped("");
    },
  );

  return (
    <Dialog open={props.open} onOpenChange={props.onOpenChange}>
      <DialogContent class="max-w-md">
        <DialogHeader>
          <DialogTitle>{props.title}</DialogTitle>
          <DialogDescription>{props.description}</DialogDescription>
        </DialogHeader>
        <ErrorText error={props.error} />
        {props.requireText === undefined ? undefined : (
          <label class="mt-3 grid gap-1.5 text-xs">
            <span class="text-muted-foreground">
              Type <code class="font-mono text-foreground">{props.requireText}</code> to confirm.
            </span>
            <Input
              value={typed()}
              aria-label={`Type ${props.requireText} to confirm`}
              autocomplete="off"
              onInput={(event) => setTyped(event.currentTarget.value)}
            />
          </label>
        )}
        <DialogFooter class="mt-5">
          <Button
            type="button"
            variant="outline"
            disabled={props.pending}
            onClick={() => props.onOpenChange(false)}
          >
            {props.cancelLabel ?? "Cancel"}
          </Button>
          <Button
            type="button"
            variant={props.destructive ? "destructive" : "default"}
            disabled={props.pending || !matches()}
            onClick={props.onConfirm}
          >
            {props.pending ? "Working…" : (props.confirmLabel ?? "Confirm")}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
