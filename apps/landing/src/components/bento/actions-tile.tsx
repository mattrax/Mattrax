import { createMemo, For, Show } from "solid-js";
import { CircleCheckIcon, CircleIcon, LoaderCircleIcon } from "../icons";
import { createTilePlayer } from "./player";

const STEPS = [
  { key: "queued", label: "queued", time: "10:42:52", doneAt: 350 },
  { key: "delivered", label: "delivered", time: "10:42:52", doneAt: 950 },
  { key: "acknowledged", label: "acknowledged", time: "10:42:53", doneAt: 1550 },
  { key: "completed", label: "completed", time: "10:42:54", doneAt: 2400 },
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

  return (
    <article
      class="bt-tile bt-tile--actions reveal"
      data-tile="actions"
      tabindex="0"
      ref={player.ref}
      aria-labelledby="bento-actions-title"
    >
      <p class="bt-kicker">Device actions</p>
      <h3 id="bento-actions-title" class="bt-title">
        Every command, followed to the end.
      </h3>

      <div class="bt-actions" data-anim="command-steps">
        <p class="bt-command-line">$ mttx devices lock FIN-LT-0193</p>

        <ol class="bt-steps" data-command-steps aria-label="Lock command lifecycle">
          <For each={STEPS}>
            {(step, index) => (
              <li
                class="bt-command-step"
                data-step={step.key}
                data-state={stepState(index())}
              >
                <span class="bt-step-icon" aria-hidden="true">
                  <Show
                    when={stepState(index()) === "done"}
                    fallback={
                      <Show
                        when={stepState(index()) === "active"}
                        fallback={<CircleIcon class="bt-icon" />}
                      >
                        <LoaderCircleIcon class="bt-icon bt-spinner" />
                      </Show>
                    }
                  >
                    <CircleCheckIcon class="bt-icon bt-check-in" />
                  </Show>
                </span>

                <span class="bt-step-label">{step.label}</span>

                <span class="bt-sr-only">
                  {stepState(index()) === "done"
                    ? "done"
                    : stepState(index()) === "active"
                      ? "in progress"
                      : "pending"}
                </span>

                <span class="bt-step-time" aria-hidden="true">
                  <Show when={stepState(index()) === "done"}>
                    <span class="bt-time-in">{step.time}</span>
                  </Show>
                  <Show when={step.key === "completed" && stepState(index()) === "active"}>
                    <span class="bt-time-in">…</span>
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
