import { createSignal, createUniqueId, onCleanup, Show } from "solid-js";
import type { JSX } from "@solidjs/web";
import { ArrowRightIcon } from "./icons";

const base =
  "group inline-flex min-h-11 shrink-0 touch-manipulation select-none items-center justify-center gap-2 whitespace-nowrap rounded-full font-sans font-semibold outline-none transition-[background-color,color,transform,box-shadow,opacity] duration-150 ease-[var(--ease-swift)] focus-visible:outline-2 focus-visible:outline-offset-2";

const variants = {
  dark: "bg-ink text-white hover:bg-[#242424] hover:shadow-[0_8px_22px_-10px_rgb(10_10_10/0.45)] active:shadow-none focus-visible:outline-ink",
  light:
    "bg-white text-ink hover:bg-[#ececec] hover:shadow-[0_8px_26px_-10px_rgb(255_255_255/0.35)] active:shadow-none focus-visible:outline-white",
} as const;

const disabledVariants = {
  dark: "bg-ink text-white focus-visible:outline-ink",
  light: "bg-white text-ink focus-visible:outline-white",
} as const;

const sizes = {
  sm: "px-4 py-2 text-[14px]",
  md: "px-5 py-3 text-[15px]",
} as const;

export interface PillButtonProps {
  href: string;
  children: JSX.Element;
  variant?: keyof typeof variants;
  size?: keyof typeof sizes;
  arrow?: boolean;
  class?: string;
  target?: string;
  rel?: string;
  "aria-label"?: string;
  /** Render as a disabled button that explains why in a tooltip. */
  disabled?: boolean;
  tooltip?: string;
}

/** Shared pill-shaped call to action used in the nav, hero and closing CTA. */
export function PillButton(props: PillButtonProps) {
  const tooltipId = `pill-tooltip-${createUniqueId()}`;
  const [tooltipOpen, setTooltipOpen] = createSignal(false);
  let hideTimer: ReturnType<typeof setTimeout> | undefined;

  onCleanup(() => {
    if (hideTimer !== undefined) clearTimeout(hideTimer);
  });

  const classes = () => {
    const variant = props.variant ?? "dark";
    return [
      base,
      props.disabled ? disabledVariants[variant] : variants[variant],
      sizes[props.size ?? "md"],
      props.disabled ? "cursor-not-allowed opacity-55" : "motion-safe:active:scale-[0.97]",
      props.class,
    ]
      .filter(Boolean)
      .join(" ");
  };

  const arrow = (
    <Show when={props.arrow}>
      <ArrowRightIcon class="size-4 shrink-0 transition-transform duration-150 ease-[var(--ease-swift)] motion-safe:group-hover:translate-x-0.5 motion-safe:group-focus-visible:translate-x-0.5 motion-safe:group-active:translate-x-1" />
    </Show>
  );

  if (!props.disabled) {
    return (
      <a
        href={props.href}
        class={classes()}
        target={props.target}
        rel={props.rel}
        aria-label={props["aria-label"]}
      >
        <span>{props.children}</span>
        {arrow}
      </a>
    );
  }

  const showTooltipOnTap = () => {
    setTooltipOpen(true);
    if (hideTimer !== undefined) clearTimeout(hideTimer);
    hideTimer = setTimeout(() => {
      hideTimer = undefined;
      setTooltipOpen(false);
    }, 2400);
  };

  return (
    <span
      class="pill-tooltip-wrap relative inline-flex shrink-0"
      data-variant={props.variant ?? "dark"}
      data-tooltip-open={tooltipOpen() ? "true" : undefined}
    >
      <button
        type="button"
        aria-disabled="true"
        aria-describedby={tooltipId}
        aria-label={props["aria-label"]}
        class={classes()}
        onClick={(event) => {
          event.preventDefault();
          showTooltipOnTap();
        }}
      >
        <span>{props.children}</span>
        {arrow}
      </button>
      <span id={tooltipId} role="tooltip" class="pill-tooltip">
        {props.tooltip ?? "Launching soon"}
      </span>
    </span>
  );
}
