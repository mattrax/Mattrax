import type { ComponentProps } from "@solidjs/web";
import { splitProps } from "./lib/solid";
import { cn } from "./lib/cn";
import { slotElement } from "./lib/slot";
export const fieldBase =
  "w-full rounded-md border border-input bg-card px-2.5 text-xs text-foreground shadow-card outline-none transition duration-150 placeholder:text-subtle-foreground focus-visible:border-ring focus-visible:ring-3 focus-visible:ring-ring/20 disabled:cursor-not-allowed disabled:opacity-50 aria-invalid:border-destructive aria-invalid:ring-destructive/15";
function Input(props: ComponentProps<"input">) {
  const [local, others] = splitProps(props, ["class", "type"]);
  return <input type={local.type ?? "text"} data-slot="input" class={cn(fieldBase, "h-8", local.class)} {...others} />;
}
function Textarea(props: ComponentProps<"textarea">) {
  const [local, others] = splitProps(props, ["class"]);
  return <textarea data-slot="textarea" class={cn(fieldBase, "min-h-20 resize-y py-2 leading-5", local.class)} {...others} />;
}
const Label = slotElement("label", "label", "flex select-none items-center gap-1 text-xs font-medium text-foreground peer-disabled:cursor-not-allowed peer-disabled:opacity-60");
const Field = slotElement("div", "field", "grid gap-1.5");
const FieldHint = slotElement("p", "field-hint", "text-xs leading-4 text-muted-foreground");
const FieldError = slotElement("p", "field-error", "text-xs leading-4 text-destructive", { role: "alert" });
export { Field, FieldError, FieldHint, Input, Label, Textarea };
