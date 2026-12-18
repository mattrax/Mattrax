import { Check, ChevronDown, ChevronRight, Eye, EyeOff, X } from "./icons";
import { cn } from "./lib/cn";
import { classed, divSlot, slotElement } from "./lib/slot";
import { splitProps } from "./lib/solid";
import { type ComponentProps, Dynamic, type JSX } from "@solidjs/web";
import { Checkbox as CheckboxPrimitive, CheckboxIndicator } from "@ui-sdk/solid/checkbox";
import { Dialog as DialogPrimitive, DialogBackdrop, DialogClose, DialogContent as DialogContentPrimitive, DialogDescription, DialogTitle, DialogTrigger } from "@ui-sdk/solid/dialog";
import { HoverCard as HoverCardPrimitive, HoverCardContent as HoverCardContentPrimitive, HoverCardTrigger as HoverCardTriggerPrimitive } from "@ui-sdk/solid/hover-card";
import { Menu, MenuCheckboxItem, MenuContent, MenuGroup, MenuGroupLabel, MenuItem, MenuRadioGroup, MenuRadioItem, MenuSeparator, MenuShortcut, MenuTrigger } from "@ui-sdk/solid/menu";
import { SegmentedControl as SegmentedControlPrimitive, SegmentedControlIndicator, SegmentedControlItem } from "@ui-sdk/solid/segmented-control";
import { Select as SelectPrimitive, SelectContent, SelectGroup, SelectItem, SelectItemIndicator, SelectLabel, SelectTrigger, SelectValue } from "@ui-sdk/solid/select";
import { Switch as SwitchPrimitive, SwitchThumb } from "@ui-sdk/solid/switch";
import { Tabs as TabsPrimitive, TabsIndicator, TabsList, TabsPanel, TabsTab } from "@ui-sdk/solid/tabs";
import { Tooltip as TooltipPrimitive, TooltipContent, TooltipTrigger as TooltipTriggerPrimitive } from "@ui-sdk/solid/tooltip";
import { cva, type VariantProps } from "class-variance-authority";
import { createContext, createSignal, For, Show, useContext } from "solid-js";

const badgeVariants = cva("inline-flex h-5 shrink-0 items-center gap-1 rounded-sm border px-1.5 text-xs font-medium tracking-normal whitespace-nowrap [&_svg:not([class*='size-'])]:size-3", {
    variants: {
      variant: {
        default: "border-transparent bg-primary text-primary-foreground", secondary: "border-transparent bg-secondary text-secondary-foreground", outline: "border-border bg-card text-muted-foreground", subtle: "border-transparent bg-hover text-muted-foreground",
        success: "border-transparent bg-success/10 text-success", warning: "border-transparent bg-warning/10 text-warning", destructive: "border-transparent bg-destructive/10 text-destructive", info: "border-transparent bg-info/10 text-info", brand: "border-transparent bg-brand-muted text-brand", },
    }, defaultVariants: { variant: "outline" }, },);
export type BadgeProps = ComponentProps<"span"> &
  VariantProps<typeof badgeVariants> & { dot?: "success" | "warning" | "destructive" | "info" | "neutral" };
const dotColour: Record<NonNullable<BadgeProps["dot"]>, string> = {
  success: "bg-success", warning: "bg-warning", destructive: "bg-destructive", info: "bg-info", neutral: "bg-muted-foreground", };
function Badge(props: BadgeProps) {
  const [local, others] = splitProps(props, ["class", "variant", "dot", "children"]);
  return (<span data-slot="badge" class={cn(badgeVariants({ variant: local.variant }), local.class)} {...others}>
      {local.dot ? <span aria-hidden="true" class={cn("size-1.5 shrink-0 rounded-full", dotColour[local.dot])} /> : null}
      {local.children}
    </span>);
}
export { Badge, badgeVariants };
const buttonVariants = cva([
    "group/button group relative inline-flex shrink-0 select-none items-center justify-center gap-1.5", "whitespace-nowrap rounded-md border border-transparent font-medium tracking-[-0.006em]", "outline-none transition-[background-color,border-color,color,box-shadow,transform,opacity]",
    "duration-150 ease-out focus-visible:border-ring focus-visible:ring-3 focus-visible:ring-ring/30", "disabled:pointer-events-none disabled:opacity-45 aria-disabled:pointer-events-none aria-disabled:opacity-45 data-pending:!opacity-100 data-pending:cursor-progress",
    "motion-safe:active:scale-[0.985] disabled:motion-safe:active:scale-100 aria-disabled:motion-safe:active:scale-100 [&_svg]:pointer-events-none [&_svg]:shrink-0", ].join(" "), {
    variants: {
      variant: {
        default: "bg-primary text-primary-foreground shadow-card hover:bg-primary/90", outline: "border-border bg-card text-foreground shadow-card hover:border-border-strong hover:bg-hover", secondary: "bg-secondary text-secondary-foreground hover:bg-active",
        ghost: "text-muted-foreground hover:bg-hover hover:text-foreground", destructive: "bg-destructive text-destructive-foreground hover:bg-destructive/90", link: "h-auto border-0 bg-transparent px-0 text-brand underline-offset-4 hover:underline", }, size: {
        default: "h-8 px-3 text-xs [&_svg:not([class*='size-'])]:size-4", xs: "h-6 gap-1 rounded-md px-2 text-xs [&_svg:not([class*='size-'])]:size-3.5", sm: "h-7 gap-1.5 rounded-md px-2.5 text-xs [&_svg:not([class*='size-'])]:size-3.5", lg: "h-9 px-4 text-sm [&_svg:not([class*='size-'])]:size-4",
        icon: "size-8 p-0 [&_svg:not([class*='size-'])]:size-4", "icon-xs": "size-6 rounded-md p-0 [&_svg:not([class*='size-'])]:size-3.5", "icon-sm": "size-7 rounded-md p-0 [&_svg:not([class*='size-'])]:size-3.5", "icon-lg": "size-9 p-0 [&_svg:not([class*='size-'])]:size-4", }, },
    defaultVariants: { variant: "default", size: "default" }, },);
type ButtonOwnProps = VariantProps<typeof buttonVariants> & {
  as?: "button" | "a"; pending?: boolean; class?: string; children?: JSX.Element;
};
export type ButtonProps = ButtonOwnProps &
  Omit<ComponentProps<"button">, "class" | "children"> & Omit<ComponentProps<"a">, "class" | "children">;
function Button(props: ButtonProps) {
  const [local, others] = splitProps(props, ["variant", "size", "as", "pending", "class", "children", "disabled", "aria-busy"]);
  const busy = () => local.pending === true;
  return (
    <Dynamic component={local.as === "a" ? "a" : "button"} data-slot="button" data-size={local.size ?? "default"} data-pending={busy() ? "" : undefined} class={cn(buttonVariants({ variant: local.variant, size: local.size }), local.class)} disabled={local.as === "a" ? undefined : local.disabled || busy()} aria-busy={busy() ? "true" : local["aria-busy"]} {...others}>
      {busy() ? <Spinner class="size-3.5" /> : null}
      {local.children}
    </Dynamic>);
}
export { Button, buttonVariants };
function Card(props: ComponentProps<"div"> & { interactive?: boolean }) {
  const [local, others] = splitProps(props, ["class", "interactive"]);
  return (
    <div data-slot="card" data-interactive={local.interactive ? "" : undefined} class={cn( "flex flex-col rounded-xl border border-border bg-card text-card-foreground shadow-card", "data-interactive:cursor-pointer data-interactive:transition data-interactive:duration-150 data-interactive:ease-out data-interactive:hover:border-border-strong data-interactive:hover:shadow-popover data-interactive:active:scale-100", local.class, )} {...others} />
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
type CheckboxProps = ComponentProps<typeof CheckboxPrimitive> & { class?: string; children?: JSX.Element };
function Checkbox(props: CheckboxProps) {
  const [local, others] = splitProps(props, ["class", "children"]);
  return (
    <CheckboxPrimitive class={cn( "flex size-4 shrink-0 items-center justify-center rounded-xs border border-input bg-card text-primary-foreground outline-none transition", "hover:border-border-strong focus-visible:border-ring focus-visible:ring-3 focus-visible:ring-ring/25", "data-checked:border-primary data-checked:bg-primary data-indeterminate:border-primary data-indeterminate:bg-primary", "data-disabled:cursor-not-allowed data-disabled:opacity-45", local.class)} {...others}>
      <CheckboxIndicator class="flex items-center justify-center data-unchecked:hidden">
        <Check class="size-3 animate-(--check-in)" style={{ "--check-in": "mt-check-in 150ms ease-out" }} stroke-width={3} />
      </CheckboxIndicator>
      {local.children}
    </CheckboxPrimitive>);
}
type SwitchProps = ComponentProps<typeof SwitchPrimitive> & { class?: string };
function Switch(props: SwitchProps) {
  const [local, others] = splitProps(props, ["class"]);
  return (
    <SwitchPrimitive class={cn( "relative inline-flex h-4.5 w-8 shrink-0 cursor-pointer items-center rounded-full border border-transparent bg-border-strong p-0 outline-none transition-colors duration-150 ease-out", "focus-visible:ring-3 focus-visible:ring-ring/30 data-checked:bg-primary data-disabled:cursor-not-allowed data-disabled:opacity-45", local.class)} {...others}>
      <SwitchThumb class={cn("pointer-events-none block size-3.5 rounded-full bg-card shadow-card transition-transform duration-200 ease-out", "translate-x-0.5 data-checked:translate-x-3.75")} />
    </SwitchPrimitive>);
}
function CheckboxField(props: {
  checked?: boolean; onCheckedChange?: (checked: boolean) => void; disabled?: boolean;
  label: JSX.Element; description?: JSX.Element; class?: string;
}) {
  return (<label class={cn("flex cursor-pointer items-start gap-2.5 rounded-md py-1.5 text-xs leading-5", props.disabled && "cursor-not-allowed opacity-60", props.class)}>
      <Checkbox checked={props.checked ?? false} onCheckedChange={(checked) => props.onCheckedChange?.(checked === true)} disabled={props.disabled} class="mt-0.5" />
      <span class="grid gap-0.5">
        <span class="font-medium text-foreground">{props.label}</span>
        {props.description ? <span class="text-xs text-muted-foreground">{props.description}</span> : null}
      </span>
    </label>);
}
export { Checkbox, CheckboxField, Switch };
const Dialog = DialogPrimitive;
const closeButtonClass = "absolute flex size-7 items-center justify-center rounded-md text-muted-foreground outline-none transition-colors hover:bg-hover hover:text-foreground focus-visible:ring-3 focus-visible:ring-ring/30";
const backdropClass = "fixed inset-0 z-50 bg-scrim backdrop-blur-xs transition-opacity duration-150 ease-out data-[starting-style]:opacity-0 data-[ending-style]:opacity-0";
function OverlayCloseButton(props: ComponentProps<typeof DialogClose> & { class?: string }) {
  const [local, others] = splitProps(props, ["class"]);
  return (<DialogClose aria-label="Close" class={cn(closeButtonClass, local.class)} {...others}>
      <X class="size-4" />
    </DialogClose>);
}
function DialogContent(props: ComponentProps<typeof DialogContentPrimitive> & { class?: string; children?: JSX.Element; showCloseButton?: boolean }) {
  const [local, others] = splitProps(props, ["class", "children", "showCloseButton"]);
  return (<>
      <DialogBackdrop data-slot="dialog-backdrop" class={backdropClass} />
      <DialogContentPrimitive data-slot="dialog-content" class={cn( "fixed left-1/2 top-1/2 z-50 flex max-h-dvh w-full max-w-lg -translate-x-1/2 -translate-y-1/2 flex-col gap-4", "overflow-y-auto rounded-xl border border-border bg-popover p-5 text-popover-foreground shadow-panel outline-none", "transition duration-200 ease-out", "data-[starting-style]:scale-95 data-[starting-style]:opacity-0 data-[ending-style]:scale-95 data-[ending-style]:opacity-0", local.class)} {...others}>
        {local.children}
        {local.showCloseButton === false ? null : <OverlayCloseButton class="right-3 top-3" />}
      </DialogContentPrimitive>
    </>);
}
const DialogHeader = divSlot(undefined, "grid gap-1 pr-6");
const DialogFooter = divSlot(undefined, "-mx-5 -mb-5 mt-1 flex flex-wrap items-center justify-end gap-2 rounded-b-xl border-t border-border bg-surface px-5 py-3");
const DialogTitleText = classed(DialogTitle, "text-sm font-semibold leading-6 tracking-tight");
const DialogDescriptionText = classed(DialogDescription, "text-xs leading-5 text-muted-foreground");
export {
  Dialog, DialogClose, DialogContent, DialogDescriptionText as DialogDescription, DialogFooter, DialogHeader, DialogTitleText as DialogTitle, DialogTrigger, closeButtonClass, backdropClass, OverlayCloseButton, };
export type DotMatrixPattern = "wave" | "spiral" | "rain" | "ripple" | "snake" | "scan";
export type DotMatrixSize = 12 | 16 | 18 | 20 | 24 | 28 | 34;
export type DotMatrixState = "loading" | "success" | "error";
const COLS = 6;
const ROWS = 5;
const CHECK = new Set(["1:0", "2:1", "3:2", "2:3", "1:4", "0:5"]);
const CROSS = new Set(["0:0", "1:1", "2:2", "3:3", "4:4", "0:5", "1:4", "2:3", "3:2", "4:1"]);
const key = (row: number, col: number) => `${row}:${col}`;
const delayFor = (pattern: DotMatrixPattern, row: number, col: number): number => {
  const centreRow = (ROWS - 1) / 2;
  const centreCol = (COLS - 1) / 2;
  switch (pattern) {
    case "wave": return col * 0.09 + row * 0.025;
    case "spiral": {
      const radius = Math.max(Math.abs(row - centreRow), Math.abs(col - centreCol));
      const angle = Math.atan2(row - centreRow, col - centreCol);
      return radius * 0.2 + ((angle + Math.PI) / (Math.PI * 2)) * 0.14;
    }
    case "rain": return row * 0.11 + col * 0.035;
    case "ripple": return Math.hypot((col - centreCol) * 0.72, row - centreRow) * 0.1;
    case "snake": return (row * COLS + (row % 2 === 0 ? col : COLS - 1 - col)) * 0.025;
    case "scan": return col * 0.13 + Math.abs(row - (ROWS - 1) / 2) * 0.02;
  }
};
const fillRank = (row: number, col: number) => row * COLS + (row % 2 === 0 ? col : COLS - 1 - col);
export type DotMatrixProps = Omit<ComponentProps<"span">, "children"> & {
  pattern?: DotMatrixPattern;
  state?: DotMatrixState;
  value?: number;
  size?: DotMatrixSize;
  label?: string;
  decorative?: boolean;
  class?: string;
};
const dots = Array.from({ length: COLS * ROWS }, (_, index) => ({ row: Math.floor(index / COLS), col: index % COLS,}));
export function DotMatrix(props: DotMatrixProps) {
  const [local, others] = splitProps(props, ["pattern", "state", "value", "size", "label", "decorative", "class"]);
  const pattern = () => local.pattern ?? "wave";
  const state = () => local.state ?? "loading";
  const determinate = () => state() === "loading" && local.value !== undefined;
  const percent = () => Math.min(100, Math.max(0, local.value ?? 0));
  const litCount = () => Math.round((percent() / 100) * COLS * ROWS);
  const shape = () => (state() === "success" ? CHECK : state() === "error" ? CROSS : undefined);
  const lit = (row: number, col: number) => {
    if (shape()) return shape()!.has(key(row, col));
    if (determinate()) return fillRank(row, col) < litCount();
    return true;
  };
  const tone = (row: number, col: number) => {
    if (!lit(row, col)) return "bg-border";
    if (state() === "success") return "bg-success";
    if (state() === "error") return "bg-destructive";
    return determinate() ? "bg-info" : "bg-brand-solid";
  };
  const width = () => local.size ?? 24;
  return (<span
      data-slot="dot-matrix"
      data-state={state()}
      data-value={determinate() ? Math.round(percent()) : undefined}
      role={local.decorative ? undefined : determinate() ? "progressbar" : "status"}
      aria-label={local.decorative ? undefined : (local.label ?? (state() === "success" ? "Done" : state() === "error" ? "Failed" : "Loading"))}
      aria-valuemin={!local.decorative && determinate() ? 0 : undefined}
      aria-valuemax={!local.decorative && determinate() ? 100 : undefined}
      aria-valuenow={!local.decorative && determinate() ? Math.round(percent()) : undefined}
      aria-hidden={local.decorative ? "true" : undefined}
      class={cn("inline-grid shrink-0 place-items-center grid-cols-(--dm-cols) grid-rows-(--dm-rows) w-(--dm-width) h-(--dm-height)", local.class)}
      style={{
        "--dm-cols": `repeat(${COLS}, 1fr)`,
        "--dm-rows": `repeat(${ROWS}, 1fr)`,
        "--dm-width": `${width()}px`,
        "--dm-height": `${(width() * ROWS) / COLS}px`, }}
      {...others}
    >
      {dots.map(({ row, col }) => (<span
          data-slot="dot-matrix-dot"
          data-animated={state() === "loading" && !determinate() ? "true" : "false"}
          data-enter={state() === "loading" ? "false" : "true"}
          class={cn("justify-self-center self-center rounded-full transition duration-150 ease-out w-(--dm-dot-width) aspect-square", tone(row, col), lit(row, col) ? "opacity-100" : "opacity-30")}
          style={{ "--dm-dot-width": "58%", "--mt-dot-delay": `${delayFor(pattern(), row, col)}s` }}
        />))}
    </span>);
}
type Crumb = { label: string; href?: string };
function Breadcrumb(props: { items: Crumb[]; class?: string }) {
  const [local] = splitProps(props, ["items", "class"]);
  return (<nav aria-label="Breadcrumb" class={cn("min-w-0", local.class)}>
      <ol class="flex flex-wrap items-center gap-1 text-xs text-muted-foreground">
        <For each={local.items}>
          {(item, index) => (<li class="flex min-w-0 items-center gap-1">
              <Show when={index() > 0}><ChevronRight class="size-3 shrink-0 text-subtle-foreground/70" /></Show>
              <Show when={item.href} fallback={<span class="truncate text-foreground">{item.label}</span>}>
                {(href) => <a href={href()} class="truncate outline-none transition-colors hover:text-foreground focus-visible:text-foreground">{item.label}</a>}
              </Show>
            </li>)}
        </For>
      </ol>
    </nav>);
}
function EmptyState(props: { icon?: JSX.Element; title: string; description?: JSX.Element; action?: JSX.Element; class?: string }) {
  return (<div data-slot="empty-state" class={cn("flex flex-col items-center justify-center gap-2 rounded-xl border border-dashed border-border-strong bg-card px-6 py-10 text-center", props.class)}>
      <Show when={props.icon}>
        <div class="mb-1 flex size-9 items-center justify-center rounded-lg border border-border bg-surface text-muted-foreground [&_svg]:size-4">{props.icon}</div>
      </Show>
      <div class="text-xs font-medium text-foreground">{props.title}</div>
      <Show when={props.description}><div class="max-w-sm text-xs leading-5 text-muted-foreground">{props.description}</div></Show>
      <Show when={props.action}><div class="mt-2">{props.action}</div></Show>
    </div>);
}
type AlertTone = "info" | "success" | "warning" | "destructive" | "neutral";
const alertTone: Record<AlertTone, string> = {
  info: "border-info/25 bg-info/[0.06] text-info", success: "border-success/25 bg-success/[0.06] text-success", warning: "border-warning/25 bg-warning/[0.07] text-warning", destructive: "border-destructive/25 bg-destructive/[0.06] text-destructive",
  neutral: "border-border bg-surface text-muted-foreground", };
function Alert(props: Omit<ComponentProps<"div">, "style"> & { tone?: AlertTone; icon?: JSX.Element; title?: string; action?: JSX.Element }) {
  const [local, others] = splitProps(props, ["class", "tone", "icon", "title", "action", "children"]);
  return (<div role="alert" data-slot="alert" class={cn("flex items-start gap-2.5 rounded-lg border px-3 py-2.5 text-xs leading-5", alertTone[local.tone ?? "neutral"], local.class)} {...others}>
      <Show when={local.icon}><span class="mt-px shrink-0 [&_svg]:size-4">{local.icon}</span></Show>
      <div class="min-w-0 flex-1">
        <Show when={local.title}><div class="font-semibold">{local.title}</div></Show>
        <div class={cn(local.title && "mt-0.5", "text-foreground/80")}>{local.children}</div>
      </div>
      <Show when={local.action}><div class="shrink-0">{local.action}</div></Show>
    </div>);
}
export { Alert, Breadcrumb, EmptyState, type AlertTone };
type HoverCardProps = ComponentProps<typeof HoverCardPrimitive> & { children?: JSX.Element };
function HoverCard(props: HoverCardProps) { return <HoverCardPrimitive delay={400} closeDelay={120} {...props} />; }
type HoverCardTriggerProps = ComponentProps<typeof HoverCardTriggerPrimitive> & { as?: "a" | "span" | "time"; datetime?: string };
function HoverCardTrigger(props: HoverCardTriggerProps) {
  const [local, others] = splitProps(props, ["as"]);
  const render = local.as === "span" ? (partProps: Record<string, unknown>) => <span {...partProps} /> : local.as === "time" ? (partProps: Record<string, unknown>) => <time {...partProps} /> : undefined;
  return <HoverCardTriggerPrimitive render={render} {...others} />;
}
type HoverCardContentProps = ComponentProps<typeof HoverCardContentPrimitive> & { class?: string; children?: JSX.Element };
function HoverCardContent(props: HoverCardContentProps) {
  const [local, others] = splitProps(props, ["class", "children"]);
  return (<HoverCardContentPrimitive sideOffset={8} collisionPadding={12} class={cn(
      // Reset table-cell whitespace so card copy wraps inside the card.
      "z-50 w-88 max-w-full overflow-hidden rounded-xl border border-border bg-popover text-popover-foreground whitespace-normal shadow-panel outline-none", "origin-(--ui-popup-transform-origin,top) transition duration-150 ease-out",
      "data-[starting-style]:-translate-y-1 data-[starting-style]:scale-95 data-[starting-style]:opacity-0", "data-[ending-style]:-translate-y-1 data-[ending-style]:scale-95 data-[ending-style]:opacity-0", local.class)} {...others}>
      {local.children}
    </HoverCardContentPrimitive>);
}
export { HoverCard, HoverCardContent, HoverCardTrigger };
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
export type LoadingStateProps = {
  label: string; state?: DotMatrixState; value?: number; detail?: string;
  pattern?: DotMatrixPattern; size?: DotMatrixSize; class?: string;
};
export function LoadingState(props: LoadingStateProps) {
  const [local] = splitProps(props, ["label", "state", "value", "detail", "pattern", "size", "class"]);
  const determinate = () => local.state === undefined && local.value !== undefined;
  const percent = () => Math.round(Math.min(100, Math.max(0, local.value ?? 0)));
  const detail = () => local.detail ?? (determinate() ? `${percent()}%` : undefined);
  return (
    <div data-slot="loading-state" role={determinate() ? "progressbar" : "status"} aria-live="polite" aria-label={local.label} aria-valuemin={determinate() ? 0 : undefined} aria-valuemax={determinate() ? 100 : undefined} aria-valuenow={determinate() ? percent() : undefined} class={cn("flex items-center gap-2.5 text-muted-foreground", local.class)}>
      <DotMatrix decorative pattern={local.pattern} state={local.state} value={local.value} size={local.size ?? 18} />
      <span class="min-w-0">
        <span class="block text-xs font-medium leading-4 text-foreground">{local.label}</span>
        <Show when={detail()}>{(line) => <span class="block font-mono text-xs leading-4 tabular-nums text-muted-foreground">{line()}</span>}</Show>
      </span>
    </div>);
}
type Placement = "bottom-start" | "bottom-end" | "top-start" | "top-end" | "bottom" | "top";
const AlignmentContext = createContext<{ side: "top" | "bottom"; align: "start" | "center" | "end" }>({ side: "bottom", align: "start" });
const menuSurface = "fixed z-50 min-w-44 overflow-y-auto overflow-x-hidden rounded-lg border border-border bg-popover p-1 text-popover-foreground shadow-popover outline-none";
const itemBase = "relative flex h-8 cursor-default select-none items-center gap-2 rounded-md px-2 text-xs font-normal outline-none data-highlighted:bg-hover data-disabled:pointer-events-none data-disabled:opacity-45 [&_svg]:pointer-events-none [&_svg]:shrink-0 [&_svg:not([class*='size-'])]:size-3.5";
type DropdownMenuProps = {
  open?: boolean; defaultOpen?: boolean; onOpenChange?: (open: boolean) => void; placement?: Placement; children?: JSX.Element;
};
function DropdownMenu(props: DropdownMenuProps) {
  const [local, others] = splitProps(props, ["placement", "children"]);
  const placement = () => local.placement ?? "bottom-start";
  return (<AlignmentContext
      value={{
        side: placement().startsWith("top") ? "top" : "bottom", align: placement().endsWith("start") ? "start" : placement().endsWith("end") ? "end" : "center", }}
    >
      <Menu {...others}>{local.children}</Menu>
    </AlignmentContext>);
}
const DropdownMenuTrigger = classed(MenuTrigger, "outline-none");
function DropdownMenuContent(props: Omit<ComponentProps<"div">, "style"> & {
  sideOffset?: number; class?: string; children?: JSX.Element;
  finalFocus?: Parameters<typeof MenuContent>[0]["finalFocus"];
  container?: Parameters<typeof MenuContent>[0]["container"];
}) {
  const placement = useContext(AlignmentContext);
  const [local, others] = splitProps(props, ["class", "children", "sideOffset", "finalFocus", "container"]);
  return (
    <MenuContent side={placement.side} align={placement.align} sideOffset={local.sideOffset ?? 6} finalFocus={local.finalFocus} container={local.container} class={cn(menuSurface, "data-[side=bottom]:origin-top data-[side=top]:origin-bottom data-[side=left]:origin-right data-[side=right]:origin-left transition duration-150 ease-out", "data-[starting-style]:scale-95 data-[starting-style]:opacity-0 data-[ending-style]:scale-95 data-[ending-style]:opacity-0", local.class)} {...others}>
      {local.children}
    </MenuContent>);
}
const DropdownMenuGroup = classed(MenuGroup, "py-0.5");
function DropdownMenuLabel(props: Omit<ComponentProps<"div">, "style"> & { inset?: boolean }) {
  const [local, others] = splitProps(props, ["class", "inset"]);
  return <MenuGroupLabel class={cn("text-xs font-semibold uppercase tracking-wider text-muted-foreground flex h-7 items-center px-2", local.inset && "pl-7", local.class)} {...others} />;
}
type DropdownMenuItemProps = Omit<Omit<ComponentProps<"div">, "style">, "onSelect"> & {
  value?: string; inset?: boolean; variant?: "default" | "destructive"; as?: "div" | "a";
  href?: string; target?: string; rel?: string; onSelect?: () => void | Promise<void>;
  disabled?: boolean; closeOnSelect?: boolean;
};
function DropdownMenuItem(props: DropdownMenuItemProps) {
  const [local, others] = splitProps(props, ["class", "inset", "variant", "value", "onSelect", "as", "href", "target", "rel", "children"]);
  return (<MenuItem value={local.value ?? local.onSelect?.name ?? "item"} onSelect={local.onSelect}
      render={local.as === "a" ? (partProps) => (<a {...partProps} href={local.href} target={local.target} rel={local.rel}>{local.children}</a>) : undefined}
      class={cn(itemBase, local.variant === "destructive" && "text-destructive data-highlighted:bg-destructive/10", local.inset && "pl-7", local.class)}
      {...others}>
      {local.as === "a" ? null : local.children}
    </MenuItem>);
}
type DropdownMenuCheckboxItemProps = Omit<Omit<ComponentProps<"div">, "style">, "onChange"> & {
  value?: string; checked?: boolean; onCheckedChange?: (checked: boolean) => void; disabled?: boolean; closeOnSelect?: boolean; children?: JSX.Element;
};
function DropdownMenuCheckboxItem(props: DropdownMenuCheckboxItemProps) {
  const [local, others] = splitProps(props, ["class", "checked", "onCheckedChange", "children", "value"]);
  return (<MenuCheckboxItem value={local.value ?? "item"} checked={local.checked ?? false} onCheckedChange={(checked) => local.onCheckedChange?.(checked === true)} class={cn(itemBase, "pl-7", local.class)} {...others}>
      <span class="absolute inset-y-0 left-2 flex items-center justify-center">
        <Show when={local.checked}><Check class="size-3 text-foreground" stroke-width={3} /></Show>
      </span>
      {local.children}
    </MenuCheckboxItem>);
}
function DropdownMenuRadioGroup(props: Omit<ComponentProps<"div">, "style"> & {
  value?: string; onValueChange?: (value: string) => void; children?: JSX.Element;
}) {
  const [local, others] = splitProps(props, ["class", "value", "onValueChange"]);
  return <MenuRadioGroup value={local.value} onValueChange={(value) => local.onValueChange?.(value ?? "")} class={cn("py-0.5", local.class)} {...others} />;
}
function DropdownMenuRadioItem(props: Omit<ComponentProps<"div">, "style"> & {
  value: string; children?: JSX.Element;
  indicator?: "dot" | "check" | "none";
}) {
  const [local, others] = splitProps(props, ["class", "value", "children", "indicator"]);
  const indicator = () => local.indicator ?? "dot";
  return (<MenuRadioItem value={local.value} class={cn(itemBase, indicator() === "dot" && "pl-7", indicator() === "check" && "pr-7", indicator() === "none" && "pl-2", local.class)} {...others}>
      <Show when={indicator() === "dot"}>
        <span class="absolute inset-y-0 left-2 flex items-center justify-center"><span class="size-1.5 rounded-full bg-current" /></span>
      </Show>
      {local.children}
      <Show when={indicator() === "check"}>
        <span class="absolute inset-y-0 right-2 flex items-center justify-center"><Check class="size-3 text-foreground" stroke-width={3} /></span>
      </Show>
    </MenuRadioItem>);
}
const DropdownMenuSeparator = classed(MenuSeparator, "-mx-1 my-1 h-px bg-border");
const DropdownMenuShortcut = classed(MenuShortcut, "ml-auto text-xs tracking-wider text-subtle-foreground");
function DropdownMenuArrow() { return <ChevronRight class="ml-auto size-3.5 text-subtle-foreground" />; }
export {
  DropdownMenu, DropdownMenuArrow, DropdownMenuCheckboxItem, DropdownMenuContent, DropdownMenuGroup, DropdownMenuItem, DropdownMenuLabel, DropdownMenuRadioGroup, DropdownMenuRadioItem, DropdownMenuSeparator, DropdownMenuShortcut, DropdownMenuTrigger, };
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
  return (<div data-slot="stat" class={cn("min-w-0", local.class)}>
      <div class="text-xs font-semibold uppercase tracking-wider text-muted-foreground truncate">{local.label}</div>
      <div class="mt-1.5 flex flex-wrap items-baseline gap-x-2 gap-y-0.5">
        <span data-numeric class="text-lg font-semibold leading-none tracking-tight">{local.value}</span>
        {local.trend ? (<span class={cn("inline-flex items-center gap-0.5 text-xs font-medium", local.trend.direction === "up" && "text-success", local.trend.direction === "down" && "text-destructive", local.trend.direction === "flat" && "text-muted-foreground")}>
            {trendArrow[local.trend.direction]}{local.trend.value}
          </span>) : null}
      </div>
      {local.hint ? <div class="mt-1 truncate text-xs text-muted-foreground">{local.hint}</div> : null}
    </div>);
}
export { Page, PageActions, PageDescription, PageHeader, PageHeaderBody, PageTitle, Stat };
export type PasswordInputProps = Omit<ComponentProps<"input">, "type">;
export function PasswordInput(props: PasswordInputProps) {
  const [local, others] = splitProps(props, ["class"]);
  const [visible, setVisible] = createSignal(false);
  return (<div class="relative">
      <Input {...others} type={visible() ? "text" : "password"} class={cn("pr-9", local.class)} />
      <button type="button" onClick={() => setVisible((value) => !value)} class="absolute inset-y-0 right-1 my-auto flex size-6.5 items-center justify-center rounded-sm text-muted-foreground outline-none transition duration-150 ease-out hover:bg-hover hover:text-foreground active:scale-90 focus-visible:ring-3 focus-visible:ring-ring/30" aria-pressed={visible() ? "true" : "false"} aria-label={visible() ? "Hide password" : "Show password"}>
        <Show when={visible()} fallback={<Eye class="size-3.5" />}><EyeOff class="size-3.5" /></Show>
      </button>
    </div>);
}
const Kbd = slotElement("kbd", "kbd", "inline-flex h-5 min-w-5 items-center justify-center rounded-sm border border-border bg-surface px-1 font-sans text-xs font-semibold leading-none text-muted-foreground shadow-card");
const Skeleton = slotElement("div", "skeleton", "animate-pulse bg-muted rounded-md", { "aria-hidden": "true" });
function Separator(props: Omit<ComponentProps<"div">, "style"> & { orientation?: "horizontal" | "vertical" }) {
  const [local, others] = splitProps(props, ["class", "orientation"]);
  return (<div data-slot="separator" role="separator" aria-orientation={local.orientation ?? "horizontal"} class={cn("shrink-0 bg-border", local.orientation === "vertical" ? "h-full w-px" : "h-px w-full", local.class)} {...others} />);
}
function Avatar(props: Omit<ComponentProps<"span">, "style"> & { size?: "sm" | "default" | "lg" }) {
  const [local, others] = splitProps(props, ["class", "size"]);
  return (
    <span data-slot="avatar" data-size={local.size ?? "default"} class={cn("inline-flex size-7 shrink-0 items-center justify-center overflow-hidden rounded-full bg-hover text-xs font-semibold text-muted-foreground ring-1 ring-inset ring-border data-[size=sm]:size-5 data-[size=sm]:text-xs data-[size=lg]:size-9 data-[size=lg]:text-xs", local.class)} {...others} />
  );
}
function IdentityRow(props: Omit<ComponentProps<"span">, "style" | "children"> & {
  media: JSX.Element; label: JSX.Element; subtitle?: JSX.Element; trailing?: JSX.Element; labelClass?: string;
}) {
  const [local, others] = splitProps(props, ["class", "media", "label", "subtitle", "trailing", "labelClass"]);
  return (<span data-slot="identity-row" class={cn("flex min-w-0 items-center gap-2.5", local.class)} {...others}>
      {local.media}
      <span class="min-w-0 flex-1">
        <span class={cn("block truncate text-xs font-medium leading-4 text-foreground", local.labelClass)}>{local.label}</span>
        <Show when={local.subtitle}><span class="mt-0.5 block truncate text-xs leading-4 text-muted-foreground">{local.subtitle}</span></Show>
      </span>
      {local.trailing}
    </span>);
}
export { Avatar, IdentityRow, Kbd, Separator, Skeleton };
export type ProgressTone = "brand" | "success" | "warning" | "destructive" | "info" | "muted";
const toneClass: Record<ProgressTone, string> = {
  brand: "bg-brand-solid", success: "bg-success", warning: "bg-warning", destructive: "bg-destructive", info: "bg-info", muted: "bg-muted-foreground/40", };
export type ProgressProps = {
   value: number; max?: number;
   label: string; tone?: ProgressTone;
   showValue?: boolean;
  valueLabel?: string; class?: string;
};
function Progress(props: ProgressProps) {
  const [local] = splitProps(props, ["value", "max", "label", "tone", "showValue", "valueLabel", "class"]);
  const max = () => local.max ?? 100;
  const value = () => Math.min(max(), Math.max(0, local.value));
  const percent = () => (max() > 0 ? (value() / max()) * 100 : 0);
  return (<div class={cn("w-full", local.class)}>
      <Show when={local.showValue}>
        <div class="mb-1 flex items-baseline justify-between gap-2 text-xs text-muted-foreground">
          <span class="truncate">{local.label}</span>
          <span class="shrink-0 font-mono tabular-nums">{local.valueLabel ?? `${Math.round(percent())}%`}</span>
        </div>
      </Show>
      <div role="progressbar" aria-label={local.label} aria-valuemin={0} aria-valuemax={max()} aria-valuenow={value()} aria-valuetext={local.valueLabel} data-slot="progress" class="h-1.5 w-full overflow-hidden rounded-full bg-muted">
        <div class={cn("h-full rounded-full w-(--progress-width) transition-all duration-200 ease-out", toneClass[local.tone ?? "brand"])} style={{ "--progress-width": `${percent()}%` }} />
      </div>
    </div>);
}
export type ProgressSegment = { readonly label: string; readonly value: number; readonly class: string };
export type SegmentedProgressProps = {
  segments: ReadonlyArray<ProgressSegment>;
   label: string; class?: string;
};
function SegmentedProgress(props: SegmentedProgressProps) {
  const [local] = splitProps(props, ["segments", "label", "class"]);
  const total = () => local.segments.reduce((sum, segment) => sum + segment.value, 0);
  const visible = () => local.segments.filter((segment) => segment.value > 0);
  const summary = () => {
    const counts = visible().map((segment) => `${segment.value} ${segment.label.toLowerCase()}`).join(", ");
    return counts ? `${local.label}: ${counts}` : local.label;
  };
  return (<Show when={total() > 0}>
      <div role="img" aria-label={summary()} data-slot="segmented-progress" class={cn("flex h-2 w-full gap-px overflow-hidden rounded-full bg-hover", local.class)}>
        <For each={visible()}>
          {(segment) => (
            <span class={cn("h-full w-(--segment-width) first:rounded-l-full last:rounded-r-full", segment.class)} style={{ "--segment-width": `${(segment.value / total()) * 100}%` }} />)}
        </For>
      </div>
    </Show>);
}
export type IndeterminateBarProps = {
   label?: string; class?: string;
};
function IndeterminateBar(props: IndeterminateBarProps) {
  const [local] = splitProps(props, ["label", "class"]);
  return (<div role={local.label ? "progressbar" : undefined} aria-label={local.label} aria-hidden={local.label ? undefined : "true"} data-slot="indeterminate-bar" class={cn("h-0.5 w-full overflow-hidden rounded-full bg-border", local.class)}>
      <div class="animate-pulse h-full w-2/5 bg-gradient-to-r from-brand/0 via-brand to-brand/0" />
    </div>);
}
export { IndeterminateBar, Progress, SegmentedProgress };
type SegmentedControlProps = ComponentProps<typeof SegmentedControlPrimitive> & { class?: string; children?: JSX.Element };
function SegmentedControl(props: SegmentedControlProps) {
  const [local, others] = splitProps(props, ["class", "children"]);
  return (<SegmentedControlPrimitive class={cn("relative inline-flex h-7 items-center gap-0.5 rounded-md border border-border bg-surface p-0.5", local.class)} {...others}>
      <SegmentedControlIndicator class="absolute inset-y-0.5 rounded-sm bg-card shadow-card transition-none" />
      {local.children}
    </SegmentedControlPrimitive>);
}
const SegmentedControlItemBox = classed(SegmentedControlItem, "relative z-10 inline-flex h-6 items-center justify-center rounded-sm px-2.5 text-xs font-medium text-muted-foreground outline-none transition-colors hover:text-foreground focus-visible:ring-3 focus-visible:ring-ring/25 data-checked:text-foreground data-disabled:opacity-45");
export { SegmentedControl, SegmentedControlItemBox as SegmentedControlItem };
const Select = SelectPrimitive;
const triggerClass = "flex h-8 w-full items-center justify-between gap-2 rounded-md border border-input bg-card px-2.5 text-xs text-foreground outline-none transition hover:border-border-strong focus-visible:border-ring focus-visible:ring-3 focus-visible:ring-ring/20 disabled:cursor-not-allowed disabled:opacity-50";
const SelectTriggerBox = classed(SelectTrigger, triggerClass);
const SelectValueBox = classed(SelectValue, "min-w-0 flex-1 truncate text-left data-placeholder:text-subtle-foreground");
const SelectContentBox = classed(SelectContent, "z-50 max-h-72 min-w-(--ui-anchor-width,10rem) overflow-y-auto rounded-lg border border-border bg-popover p-1 text-popover-foreground shadow-popover outline-none data-[side=bottom]:origin-top data-[side=top]:origin-bottom data-[side=left]:origin-right data-[side=right]:origin-left transition duration-150 ease-out data-[starting-style]:scale-95 data-[starting-style]:opacity-0 data-[ending-style]:scale-95 data-[ending-style]:opacity-0", { sideOffset: 6 });
const SelectLabelBox = classed(SelectLabel, "text-xs font-semibold uppercase tracking-wider text-muted-foreground flex h-7 items-center px-2");
function SelectItemBox(props: ComponentProps<typeof SelectItem> & { class?: string }) {
  const [local, others] = splitProps(props, ["class"]);
  return (<SelectItem class={cn("relative flex h-8 cursor-default select-none items-center gap-2 rounded-md px-2 pl-7 text-xs outline-none transition-colors duration-100", "data-highlighted:bg-hover data-disabled:pointer-events-none data-disabled:opacity-45", local.class)} {...others}>
      <span class="absolute inset-y-0 left-2 flex items-center justify-center">
        <SelectItemIndicator><Check class="size-3 text-foreground" stroke-width={3} /></SelectItemIndicator>
      </span>
      {props.children}
    </SelectItem>);
}
function SelectChevron() { return <ChevronDown class="size-3.5 shrink-0 text-muted-foreground" />; }
function NativeSelect(props: ComponentProps<"select">) {
  const [local, others] = splitProps(props, ["class"]);
  return <select data-slot="native-select" class={cn(fieldBase, "h-8", local.class)} {...others} />;
}
export {
  NativeSelect, Select, SelectChevron, SelectContentBox as SelectContent, SelectGroup, SelectItemBox as SelectItem, SelectLabelBox as SelectLabel, SelectTriggerBox as SelectTrigger, SelectValueBox as SelectValue, };
const Sheet = DialogPrimitive;
const SheetTrigger = DialogTrigger;
const SheetClose = DialogClose;
function SheetContent(props: ComponentProps<typeof DialogContentPrimitive> & {
  class?: string; children?: JSX.Element; showCloseButton?: boolean; side?: "right" | "left";
}) {
  const [local, others] = splitProps(props, ["class", "children", "showCloseButton", "side"]);
  return (<>
      <DialogBackdrop class={backdropClass} />
      <DialogContentPrimitive class={cn( "fixed inset-y-0 right-0 z-50 flex w-full max-w-md flex-col gap-5 overflow-y-auto border-l border-border bg-background p-5 shadow-panel outline-none", "transition-transform duration-200 ease-in-out data-[starting-style]:translate-x-full data-[ending-style]:translate-x-full", local.class)} {...others}>
        {local.children}
        {local.showCloseButton === false ? null : <OverlayCloseButton class="right-4 top-4" />}
      </DialogContentPrimitive>
    </>);
}
const SheetHeader = divSlot(undefined, "grid gap-1 pr-8");
const SheetFooter = divSlot(undefined, "mt-auto flex flex-wrap items-center justify-end gap-2 border-t border-border pt-4");
const SheetTitle = classed(DialogTitle, "text-sm font-semibold leading-6 tracking-tight");
const SheetDescription = classed(DialogDescription, "text-xs leading-5 text-muted-foreground");
export {
  Sheet, SheetClose, SheetContent, SheetDescription, SheetFooter, SheetHeader, SheetTitle, SheetTrigger, };
export function Spinner(props: ComponentProps<"span"> & { class?: string }) {
  const [local, others] = splitProps(props, ["class"]);
  return <span role="status" aria-label="Loading" data-slot="spinner" class={cn("inline-block size-4 shrink-0 animate-spin rounded-full border-2 border-current border-r-transparent align-middle", local.class)} {...others} />;
}
function Table(props: ComponentProps<"table"> & { containerClass?: string }) {
  const [local, others] = splitProps(props, ["class", "containerClass"]);
  return (<div data-slot="table-container" class={cn("relative w-full overflow-x-auto rounded-xl border border-border bg-card", local.containerClass)}>
      <table data-slot="table" class={cn("w-full caption-bottom border-collapse text-xs", local.class)} {...others} />
    </div>);
}
const TableHeader = slotElement("thead", undefined, "[&_tr]:border-b [&_tr]:border-border");
const TableBody = slotElement("tbody", undefined, "[&_tr:last-child]:border-0");
const TableRow = slotElement("tr", undefined, "border-b border-border transition-colors duration-100 hover:bg-hover data-selected:bg-hover");
const TableHead = slotElement("th", undefined, "text-xs font-semibold uppercase tracking-wider text-muted-foreground h-8 whitespace-nowrap px-3 text-left align-middle first:pl-4 last:pr-4");
const TableCell = slotElement("td", undefined, "h-9 whitespace-nowrap px-3 align-middle first:pl-4 last:pr-4");
const TableCaption = slotElement("caption", undefined, "mt-3 text-xs text-muted-foreground");
export { Table, TableBody, TableCaption, TableCell, TableHead, TableHeader, TableRow };
const Tabs = TabsPrimitive;
function TabsListBox(props: ComponentProps<typeof TabsList> & { class?: string }) {
  const [local, others] = splitProps(props, ["class", "children"]);
  return (<TabsList class={cn("relative inline-flex h-8 items-center gap-0.5 rounded-lg border border-border bg-surface p-0.5", local.class)} {...others}>
      {local.children}
      <TabsIndicator class={cn( "pointer-events-none absolute left-0 top-0 z-0 rounded-md bg-card shadow-card", "h-(--active-tab-height) w-(--active-tab-width) translate-x-(--active-tab-left) translate-y-(--active-tab-top)", "transition-all duration-200 ease-in-out data-[activation-direction=none]:transition-none")} />
    </TabsList>);
}
const TabsTabItem = classed(TabsTab, "relative z-10 inline-flex h-7 items-center justify-center gap-1.5 rounded-md px-2.5 text-xs font-medium text-muted-foreground outline-none transition duration-150 ease-out active:scale-95 hover:text-foreground focus-visible:ring-3 focus-visible:ring-ring/25 data-selected:text-foreground");
const TabsPanelBox = classed(TabsPanel, "outline-none");
export { Tabs, TabsIndicator, TabsListBox as TabsList, TabsPanelBox as TabsPanel, TabsTabItem as TabsTab };
type TooltipProps = ComponentProps<typeof TooltipPrimitive> & { children?: JSX.Element };
function Tooltip(props: TooltipProps) { return <TooltipPrimitive delay={300} {...props} />; }
type TooltipTriggerProps = ComponentProps<typeof TooltipTriggerPrimitive> & { as?: "button" | "span" };
function TooltipTrigger(props: TooltipTriggerProps) {
  const [local, others] = splitProps(props, ["as"]);
  return <TooltipTriggerPrimitive render={local.as === "span" ? (partProps) => <span {...partProps} /> : undefined} {...others} />;
}
const TooltipContentBox = classed(TooltipContent, "z-50 max-w-64 rounded-md border border-border bg-popover px-2 py-1.5 text-xs leading-4 whitespace-normal text-popover-foreground shadow-popover outline-none origin-(--ui-popup-transform-origin,top) transition duration-150 ease-out data-[starting-style]:translate-y-0.5 data-[starting-style]:opacity-0 data-[ending-style]:translate-y-0.5 data-[ending-style]:opacity-0", { sideOffset: 8 });
export { Tooltip, TooltipContentBox as TooltipContent, TooltipTrigger };