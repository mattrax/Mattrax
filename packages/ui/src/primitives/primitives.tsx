import type { ComponentProps, JSX } from "@solidjs/web";
import { Show } from "solid-js";
import { splitProps } from "../lib/solid";
import { cn } from "../lib/cn";

/** A keyboard chord, e.g. ⌘K. Purely presentational; the control owns the shortcut. */
function Kbd(props: ComponentProps<"kbd">) {
  const [local, others] = splitProps(props, ["class"]);

  return (
    <kbd
      data-slot="kbd"
      class={cn(
        "inline-flex h-5 min-w-5 items-center justify-center rounded-sm border border-border bg-surface px-1",
        "font-sans text-xs font-semibold leading-none text-muted-foreground shadow-card",
        local.class,
      )}
      {...others}
    />
  );
}

function Skeleton(props: Omit<ComponentProps<"div">, "style">) {
  const [local, others] = splitProps(props, ["class"]);

  return (
    <div
      data-slot="skeleton"
      aria-hidden="true"
      class={cn("animate-pulse bg-muted rounded-md", local.class)}
      {...others}
    />
  );
}

function Separator(
  props: Omit<ComponentProps<"div">, "style"> & { orientation?: "horizontal" | "vertical" },
) {
  const [local, others] = splitProps(props, ["class", "orientation"]);

  return (
    <div
      data-slot="separator"
      role="separator"
      aria-orientation={local.orientation ?? "horizontal"}
      class={cn(
        "shrink-0 bg-border",
        local.orientation === "vertical" ? "h-full w-px" : "h-px w-full",
        local.class,
      )}
      {...others}
    />
  );
}

function Avatar(props: Omit<ComponentProps<"span">, "style"> & { size?: "sm" | "default" | "lg" }) {
  const [local, others] = splitProps(props, ["class", "size"]);

  return (
    <span
      data-slot="avatar"
      data-size={local.size ?? "default"}
      class={cn(
        "inline-flex size-7 shrink-0 items-center justify-center overflow-hidden rounded-full bg-hover text-xs font-semibold text-muted-foreground ring-1 ring-inset ring-border",
        "data-[size=sm]:size-5 data-[size=sm]:text-xs data-[size=lg]:size-9 data-[size=lg]:text-xs",
        local.class,
      )}
      {...others}
    />
  );
}

/**
 * The mark-plus-name lockup used by the account and tenant switchers.
 *
 * The gap and the text column live here rather than in each trigger: when the
 * mark and the label are laid out as siblings they drift into each other, and
 * a name stacked above an email loses the shared left edge.
 */
function IdentityRow(
  props: Omit<ComponentProps<"span">, "style" | "children"> & {
    /** The leading visual: an avatar, a tenant mark or another square icon. */
    media: JSX.Element;
    label: JSX.Element;
    /** A second line, such as an email address or a role. */
    subtitle?: JSX.Element;
    /** Rendered after the text column; usually an expand chevron. */
    trailing?: JSX.Element;
    /** Override the label's type when the lockup is not the primary content. */
    labelClass?: string;
  },
) {
  const [local, others] = splitProps(props, [
    "class",
    "media",
    "label",
    "subtitle",
    "trailing",
    "labelClass",
  ]);

  return (
    <span
      data-slot="identity-row"
      class={cn("flex min-w-0 items-center gap-2.5", local.class)}
      {...others}
    >
      {local.media}
      <span class="min-w-0 flex-1">
        <span
          class={cn(
            "block truncate text-xs font-medium leading-4 text-foreground",
            local.labelClass,
          )}
        >
          {local.label}
        </span>
        <Show when={local.subtitle}>
          <span class="mt-0.5 block truncate text-xs leading-4 text-muted-foreground">
            {local.subtitle}
          </span>
        </Show>
      </span>
      {local.trailing}
    </span>
  );
}

export { Avatar, IdentityRow, Kbd, Separator, Skeleton };
