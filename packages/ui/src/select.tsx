import type { ComponentProps, JSX } from "@solidjs/web";
import { splitProps } from "./lib/solid";
import {
  Select as SelectPrimitive,
  SelectContent,
  SelectGroup,
  SelectItem,
  SelectItemIndicator,
  SelectLabel,
  SelectValue,
} from "@ui-sdk/solid/select";
import { SelectTrigger } from "@ui-sdk/solid/select";
import { cn } from "./lib/cn";
import { fieldBase } from "./input";
import { Check, ChevronDown } from "./icons";

type SelectProps = ComponentProps<typeof SelectPrimitive> & { children?: JSX.Element };

function Select(props: SelectProps) {
  return <SelectPrimitive {...props} />;
}

function SelectTriggerBox(props: ComponentProps<typeof SelectTrigger> & { class?: string }) {
  const [local, others] = splitProps(props, ["class"]);

  return (
    <SelectTrigger
      class={cn(
        "flex h-8 w-full items-center justify-between gap-2 rounded-md border border-input bg-card px-2.5 text-xs text-foreground outline-none transition",
        "hover:border-border-strong focus-visible:border-ring focus-visible:ring-3 focus-visible:ring-ring/20 disabled:cursor-not-allowed disabled:opacity-50",
        local.class,
      )}
      {...others}
    />
  );
}

function SelectValueBox(props: ComponentProps<typeof SelectValue> & { class?: string }) {
  const [local, others] = splitProps(props, ["class"]);

  return (
    <SelectValue
      class={cn(
        "min-w-0 flex-1 truncate text-left data-placeholder:text-subtle-foreground",
        local.class,
      )}
      {...others}
    />
  );
}

function SelectContentBox(props: ComponentProps<typeof SelectContent> & { class?: string }) {
  const [local, others] = splitProps(props, ["class"]);

  return (
    <SelectContent
      sideOffset={6}
      class={cn(
        "z-50 max-h-72 min-w-(--ui-anchor-width,10rem) overflow-y-auto rounded-lg border border-border bg-popover p-1 text-popover-foreground shadow-popover outline-none",
        "data-[side=bottom]:origin-top data-[side=top]:origin-bottom data-[side=left]:origin-right data-[side=right]:origin-left transition duration-150 ease-out data-[starting-style]:scale-95 data-[starting-style]:opacity-0 data-[ending-style]:scale-95 data-[ending-style]:opacity-0",
        local.class,
      )}
      {...others}
    />
  );
}

function SelectItemBox(props: ComponentProps<typeof SelectItem> & { class?: string }) {
  const [local, others] = splitProps(props, ["class"]);

  return (
    <SelectItem
      class={cn(
        "relative flex h-8 cursor-default select-none items-center gap-2 rounded-md px-2 pl-7 text-xs outline-none transition-colors duration-100",
        "data-highlighted:bg-hover data-disabled:pointer-events-none data-disabled:opacity-45",
        local.class,
      )}
      {...others}
    >
      <span class="absolute inset-y-0 left-2 flex items-center justify-center">
        <SelectItemIndicator>
          {/* Match the checkbox tick: 12px at the same 3px stroke, centred in
              the row. The icon inherits the row colour so it stays legible in
              both themes. */}
          <Check class="size-3 text-foreground" stroke-width={3} />
        </SelectItemIndicator>
      </span>
      {props.children}
    </SelectItem>
  );
}

function SelectLabelBox(props: ComponentProps<typeof SelectLabel> & { class?: string }) {
  const [local, others] = splitProps(props, ["class"]);

  return (
    <SelectLabel class={cn("text-xs font-semibold uppercase tracking-wider text-muted-foreground flex h-7 items-center px-2", local.class)} {...others} />
  );
}

function SelectChevron() {
  return <ChevronDown class="size-3.5 shrink-0 text-muted-foreground" />;
}

/**
 * The dashboard's one native select.
 *
 * It shares the Input field surface (border, radius, surface, focus ring and
 * invalid state) and keeps native keyboard, mobile, autofill and arrow
 * behaviour. It is a single element, so width and alignment classes apply to
 * the control itself rather than to a wrapper the caller cannot see.
 *
 * The height deliberately matches Input rather than adding a mobile bump:
 * selects sit in rows with inputs and dense table controls, so a mobile-only
 * 44px select made those rows disagree at every breakpoint. Dense call sites
 * can still pass their own height, exactly like Input.
 */
function NativeSelect(props: ComponentProps<"select">) {
  const [local, others] = splitProps(props, ["class"]);

  return (
    <select
      data-slot="native-select"
      class={cn(fieldBase, "h-8", local.class)}
      {...others}
    />
  );
}

export {
  NativeSelect,
  Select,
  SelectChevron,
  SelectContentBox as SelectContent,
  SelectGroup,
  SelectItemBox as SelectItem,
  SelectLabelBox as SelectLabel,
  SelectTriggerBox as SelectTrigger,
  SelectValueBox as SelectValue,
};
