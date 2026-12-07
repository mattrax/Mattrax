import { createMemo, createSignal, For, onCleanup, Show } from "solid-js";
import type { JSX } from "@solidjs/web";
import {
  ArrowUpRight,
  Check,
  ChevronRight,
  Laptop,
  Tag,
  User,
  UsersRound,
  ShieldCheck,
} from "~/components/ui/app-icons";
import type { OnboardingStep, OnboardingStepKey } from "~/lib/onboarding";
import { cn } from "~/lib/utils";

/** How far a card must travel, in pixels, before releasing it sends it to the back. */
const FLING_DISTANCE = 80;
const FLING_MILLIS = 220;
/** Cards behind the front one that stay visible, so the stack reads as a stack. */
const VISIBLE_BEHIND = 2;

const STEP_ICONS: Record<OnboardingStepKey, (props: { class?: string }) => JSX.Element> = {
  group: UsersRound,
  policy: ShieldCheck,
  assignment: Tag,
  device: Laptop,
  administrator: User,
};

/** A faint dot grid, drawn with the theme's border colour so it follows dark mode. */
const DOT_GRID = {
  "background-image": "radial-gradient(var(--color-border-strong) 1px, transparent 1px)",
  "background-size": "10px 10px",
} as const;

/**
 * The outstanding onboarding steps as a stack of cards.
 *
 * Only unfinished steps are in the stack, in checklist order. The front card
 * can be dragged away (or moved with the arrow buttons, dots and rail) and goes
 * to the back, so a new administrator always sees one concrete next action
 * while the rail beside it shows the whole path and what is already done.
 * Cards behind the front one are inert: they are decoration, not tab stops.
 */
export default function OnboardingDeck(props: { steps: ReadonlyArray<OnboardingStep> }) {
  const pending = createMemo(() => props.steps.filter((step) => !step.done));
  const [activeKey, setActiveKey] = createSignal<OnboardingStepKey>();
  const activeIndex = createMemo(() =>
    Math.max(
      0,
      pending().findIndex((step) => step.key === activeKey()),
    ),
  );

  const [dragX, setDragX] = createSignal(0);
  const [dragY, setDragY] = createSignal(0);
  const [dragging, setDragging] = createSignal(false);
  let origin: { x: number; y: number } | undefined;
  let flingTimer: ReturnType<typeof setTimeout> | undefined;
  onCleanup(() => clearTimeout(flingTimer));

  const go = (offset: number) => {
    const list = pending();
    if (list.length < 2) return;
    setActiveKey(list[(activeIndex() + offset + list.length) % list.length]?.key);
  };

  const fling = (direction: 1 | -1) => {
    if (flingTimer) return;
    setDragging(false);
    setDragX(direction * 520);
    flingTimer = setTimeout(() => {
      flingTimer = undefined;
      go(1);
      setDragX(0);
      setDragY(0);
    }, FLING_MILLIS);
  };

  const release = (event: PointerEvent) => {
    if (!origin) return;
    origin = undefined;
    (event.currentTarget as HTMLElement).releasePointerCapture?.(event.pointerId);
    if (Math.abs(dragX()) >= FLING_DISTANCE) fling(dragX() > 0 ? 1 : -1);
    else {
      setDragging(false);
      setDragX(0);
      setDragY(0);
    }
  };

  const cardStyle = (position: number) => {
    if (position === 0)
      return {
        transform: `translate3d(${dragX()}px, ${dragY()}px, 0) rotate(${dragX() * 0.04}deg)`,
        "z-index": 30,
        opacity: 1,
      };
    const depth = Math.min(position, VISIBLE_BEHIND + 1);

    return {
      transform: `translate3d(0, ${-depth * 10}px, 0) scale(${1 - depth * 0.045})`,
      "z-index": 30 - depth,
      opacity: position > VISIBLE_BEHIND ? 0 : 1 - (depth - 1) * 0.25,
    };
  };

  const total = () => props.steps.length;

  return (
    <div class="grid gap-4 sm:grid-cols-[minmax(0,21rem)_minmax(0,1fr)] sm:gap-6">
      <div>
        <div
          class="relative h-[16.5rem] select-none"
          style={{ "margin-top": `${Math.min(pending().length - 1, VISIBLE_BEHIND) * 10 + 2}px` }}
          role="group"
          aria-roledescription="carousel"
          aria-label="Steps still to do"
        >
          <For each={pending()}>
            {(step, index) => {
              const position = () =>
                (index() - activeIndex() + pending().length) % pending().length;
              const Icon = STEP_ICONS[step.key];
              const front = () => position() === 0;

              return (
                <article
                  aria-label={step.title}
                  aria-hidden={front() ? undefined : "true"}
                  inert={!front()}
                  class={cn(
                    "absolute inset-0 flex origin-bottom flex-col overflow-hidden rounded-xl border border-border bg-card shadow-card will-change-transform",
                    "motion-reduce:transition-none",
                    front() && pending().length > 1 && "touch-pan-y cursor-grab",
                    front() && dragging() && "cursor-grabbing",
                    // The front card follows the pointer with no easing; everything
                    // else (the spring back, the fling, the stack settling) eases.
                    front() && dragging()
                      ? "transition-none"
                      : "transition-[transform,opacity] duration-300 ease-swift",
                  )}
                  style={cardStyle(position())}
                  onPointerDown={(event) => {
                    if (!front() || pending().length < 2 || flingTimer) return;
                    if ((event.target as HTMLElement).closest("a, button")) return;
                    origin = { x: event.clientX, y: event.clientY };
                    setDragging(true);
                    (event.currentTarget as HTMLElement).setPointerCapture?.(event.pointerId);
                  }}
                  onPointerMove={(event) => {
                    if (!origin) return;
                    setDragX(event.clientX - origin.x);
                    setDragY((event.clientY - origin.y) * 0.25);
                  }}
                  onPointerUp={release}
                  onPointerCancel={release}
                >
                  <div
                    class="relative flex h-28 shrink-0 items-center justify-center border-b border-border bg-surface"
                    style={DOT_GRID}
                    aria-hidden="true"
                  >
                    <span class="flex size-12 items-center justify-center rounded-xl border border-border bg-card text-foreground shadow-card">
                      <Icon class="size-5" />
                    </span>
                    <span class="absolute left-2.5 top-2.5 rounded-full border border-border bg-card px-2 py-0.5 text-xs font-medium tabular-nums text-muted-foreground">
                      Step {props.steps.indexOf(step) + 1} of {total()}
                    </span>
                  </div>
                  <div class="flex min-h-0 flex-1 flex-col px-3.5 pb-3 pt-3">
                    <h3 class="text-sm font-semibold text-foreground">{step.title}</h3>
                    <p class="mt-1 text-xs leading-5 text-muted-foreground">{step.description}</p>
                    <div class="mt-auto flex items-center justify-between gap-2 pt-3">
                      <a
                        href={step.href}
                        class="inline-flex h-7 items-center gap-1 rounded-md border border-border bg-surface px-2.5 text-xs font-medium text-foreground transition-colors duration-150 ease-swift hover:border-border-strong hover:bg-hover"
                      >
                        Start
                        <ArrowUpRight class="size-3" aria-hidden="true" />
                      </a>
                      <Show when={pending().length > 1}>
                        <span class="text-xs text-muted-foreground">Drag for the next step</span>
                      </Show>
                    </div>
                  </div>
                </article>
              );
            }}
          </For>
        </div>

        <Show when={pending().length > 1}>
          <div class="mt-3 flex items-center justify-between">
            <div class="flex items-center gap-1.5">
              <For each={pending()}>
                {(step, index) => (
                  <button
                    type="button"
                    aria-label={`Show ${step.title}`}
                    aria-current={index() === activeIndex() ? "true" : undefined}
                    onClick={() => setActiveKey(step.key)}
                    class="group -m-1 p-1"
                  >
                    <span
                      class={cn(
                        "block h-1.5 rounded-full transition-[width,background-color] duration-200 ease-swift",
                        index() === activeIndex()
                          ? "w-5 bg-foreground"
                          : "w-1.5 bg-border-strong group-hover:bg-muted-foreground",
                      )}
                    />
                  </button>
                )}
              </For>
            </div>
            <div class="flex items-center gap-1">
              <button
                type="button"
                aria-label="Previous step"
                onClick={() => go(-1)}
                class="flex size-6 items-center justify-center rounded-md text-muted-foreground transition-colors duration-150 ease-swift hover:bg-hover hover:text-foreground"
              >
                <ChevronRight class="size-3.5 rotate-180" aria-hidden="true" />
              </button>
              <button
                type="button"
                aria-label="Next step"
                onClick={() => go(1)}
                class="flex size-6 items-center justify-center rounded-md text-muted-foreground transition-colors duration-150 ease-swift hover:bg-hover hover:text-foreground"
              >
                <ChevronRight class="size-3.5" aria-hidden="true" />
              </button>
            </div>
          </div>
        </Show>
      </div>

      <ol class="grid content-start gap-1" aria-label="All steps">
        <For each={props.steps}>
          {(step, index) => {
            const isActive = () => !step.done && pending()[activeIndex()]?.key === step.key;
            const body = (
              <>
                <span
                  class={cn(
                    "flex size-5 shrink-0 items-center justify-center rounded-full text-xs font-semibold tabular-nums",
                    step.done
                      ? "bg-foreground text-background"
                      : "border border-border-strong text-muted-foreground",
                  )}
                  aria-hidden="true"
                >
                  <Show when={step.done} fallback={index() + 1}>
                    <Check class="size-3" />
                  </Show>
                </span>
                <span
                  class={cn(
                    "min-w-0 flex-1 truncate text-xs font-medium",
                    step.done ? "text-muted-foreground line-through" : "text-foreground",
                  )}
                >
                  {step.title}
                </span>
                <span class="shrink-0 text-xs text-muted-foreground">
                  {step.done ? "Done" : isActive() ? "Up next" : ""}
                </span>
              </>
            );
            const rowClass = () =>
              cn(
                "flex w-full items-center gap-2.5 rounded-lg border px-2.5 py-2 text-left transition-colors duration-150 ease-swift",
                isActive() ? "border-border-strong bg-hover" : "border-transparent hover:bg-hover",
              );

            return (
              <li>
                <Show
                  when={step.done}
                  fallback={
                    <button
                      type="button"
                      class={rowClass()}
                      aria-label={`Show ${step.title}`}
                      onClick={() => setActiveKey(step.key)}
                    >
                      {body}
                    </button>
                  }
                >
                  <a href={step.href} class={rowClass()}>
                    {body}
                  </a>
                </Show>
              </li>
            );
          }}
        </For>
      </ol>
    </div>
  );
}
