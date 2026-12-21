import { createMemo, For, Show } from "solid-js";
import { CircleCheckIcon, CircleIcon, LoaderCircleIcon } from "../icons";
import { createTilePlayer } from "./player";
import { kickerClass, tileClass, titleClass } from "./tile";

const STEPS = [
  { key: "queued", label: "requested", time: "10:42:52", doneAt: 350 },
  { key: "delivered", label: "sent to device", time: "10:42:52", doneAt: 950 },
  { key: "acknowledged", label: "received", time: "10:42:53", doneAt: 1550 },
  { key: "completed", label: "done", time: "10:42:54", doneAt: 2400 },
] as const;

const DURATION = 2400;

export default function ActionsTile() {
  const player = createTilePlayer(DURATION);

  const activeIndex = createMemo(() => {
    const time = player.time();
    return STEPS.findIndex((step) => time < step.doneAt);
  });

  const stepState = (index: number) => {
    const step = STEPS[index];
    if (!step) return "pending";
    if (player.time() >= step.doneAt) return "done";
    return activeIndex() === index ? "active" : "pending";
  };

  const iconTone = (index: number) => {
    const state = stepState(index);
    const step = STEPS[index];
    if (state === "done") return step?.key === "completed" ? "text-ink" : "text-ink-muted";
    if (state === "active") return "text-ink";
    return "text-subtle";
  };

  const labelTone = (index: number) => {
    const state = stepState(index);
    const step = STEPS[index];
    if (state === "done" && step?.key === "completed") return "text-ink";
    if (state === "active") return "text-ink";
    return "text-ink-muted";
  };

  return (
    <article
      class={`${tileClass} reveal`}
      data-tile="actions"
      tabindex="0"
      ref={player.ref}
      aria-labelledby="bento-actions-title"
    >
      <p class={kickerClass}>Remote actions</p>
      <h3 id="bento-actions-title" class={titleClass}>
        Lock, restart or wipe, and know it worked.
      </h3>

      <div class="flex w-full min-w-0 flex-col pt-1" data-anim="command-steps">
        <p class="m-0 overflow-x-auto font-mono text-[12.5px] leading-[1.3] whitespace-nowrap text-ink-muted [scrollbar-width:none] [&::-webkit-scrollbar]:hidden">
          $ mttx devices lock FIN-LT-0193
        </p>

        <ol
          class="m-0 mt-3.5 flex list-none flex-col p-0"
          data-command-steps
          aria-label="Progress of the lock action"
        >
          <For each={STEPS}>
            {(step, index) => (
              <li
                class="group my-0 -mx-2 flex items-center gap-3 rounded-md px-2 py-[7px] transition-[background-color] duration-[140ms] ease-out hover:bg-[rgb(10_10_10/0.035)]"
                data-step={step.key}
                data-state={stepState(index())}
              >
                <span
                  class={`inline-flex size-4 flex-none origin-center items-center justify-center ${iconTone(index())}`}
                  aria-hidden="true"
                >
                  <Show
                    when={stepState(index()) === "done"}
                    fallback={
                      <Show
                        when={stepState(index()) === "active"}
                        fallback={<CircleIcon class="size-4 origin-center" />}
                      >
                        <LoaderCircleIcon class="size-4 origin-center motion-safe:animate-matt-spin" />
                      </Show>
                    }
                  >
                    <CircleCheckIcon class="size-4 origin-center motion-safe:animate-bt-check-in" />
                  </Show>
                </span>

                <span
                  class={`min-w-0 flex-1 font-mono text-[13px] leading-[1.2] transition-colors duration-[180ms] ease-out ${labelTone(index())}`}
                >
                  {step.label}
                </span>

                <span class="sr-only">
                  {stepState(index()) === "done"
                    ? "done"
                    : stepState(index()) === "active"
                      ? "in progress"
                      : "pending"}
                </span>

                <span
                  class="min-w-[58px] text-right font-mono text-[12px] leading-[1.2] whitespace-nowrap tabular-nums text-ink-muted"
                  aria-hidden="true"
                >
                  <Show when={stepState(index()) === "done"}>
                    <span class="motion-safe:inline-block motion-safe:animate-bt-time-in">
                      {step.time}
                    </span>
                  </Show>
                  <Show when={step.key === "completed" && stepState(index()) === "active"}>
                    <span class="motion-safe:inline-block motion-safe:animate-bt-time-in">…</span>
                  </Show>
                </span>
              </li>
            )}
          </For>
        </ol>
      </div>
    </article>
  );
}
