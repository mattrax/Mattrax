import { createMemo, For } from "solid-js";
import { createTilePlayer } from "./player";
import { bodyClass, kickerClass, tileClass, titleClass } from "./tile";

const TOTAL_DEVICES = 1284;
const COUNT_START = 250;
const COUNT_END = 2050;
const PROMOTE_AT = 2350;
const DURATION = 2700;

const DEPLOYMENTS = ["d_127", "d_128", "d_129"] as const;

const easeOutCubic = (value: number) => 1 - (1 - value) ** 3;

const formatCount = (value: number) => String(value).replaceAll(/\B(?=(\d{3})+(?!\d))/g, ",");

export default function RolloutTile() {
  const player = createTilePlayer(DURATION);

  const progress = createMemo(() => {
    const time = player.time();
    if (time <= COUNT_START) return 0;
    if (time >= COUNT_END) return 1;
    return easeOutCubic((time - COUNT_START) / (COUNT_END - COUNT_START));
  });

  const count = createMemo(() => Math.round(TOTAL_DEVICES * progress()));
  const promoted = createMemo(() => player.time() >= PROMOTE_AT);

  const status = (name: (typeof DEPLOYMENTS)[number]) => {
    if (name === "d_127") return "previous";
    if (name === "d_128") return promoted() ? "previous" : "live";
    return promoted() ? "live" : "rolling out";
  };

  return (
    <article
      class={`${tileClass} reveal`}
      data-tile="rollout"
      tabindex="0"
      ref={player.ref}
      aria-labelledby="bento-rollout-title"
    >
      <p class={kickerClass}>Rollouts &amp; undo</p>
      <h3 id="bento-rollout-title" class={titleClass}>
        Undo any change in one step.
      </h3>
      <p class={bodyClass}>
        Watch each change reach your devices, and go back to an earlier version if something
        isn&apos;t right.
      </p>

      <div class="flex w-full min-w-0 flex-col gap-2.5" data-anim="rollout-progress">
        <div class="flex items-baseline justify-between gap-2 font-mono text-[12.5px] leading-[1.2] whitespace-nowrap">
          <span class="text-ink" data-rollout-name>
            {promoted() ? "Update 129 live" : "Update 129 rolling out"}
          </span>
          <span class="text-ink-muted tabular-nums" data-rollout-count>
            {formatCount(count())} / 1,284
          </span>
        </div>

        <div
          class="h-1.5 w-full overflow-hidden rounded-full bg-[#e5e5e5]"
          role="progressbar"
          aria-label="Rollout progress"
          aria-valuemin={0}
          aria-valuemax={TOTAL_DEVICES}
          aria-valuenow={count()}
        >
          <div
            class="h-full w-full origin-left scale-x-100 rounded-full bg-ink"
            data-rollout-fill
            style={{ transform: `scaleX(${progress()})` }}
          />
        </div>

        <ol class="m-0 flex list-none gap-2 p-0 pt-1.5" aria-label="Update history">
          <For each={DEPLOYMENTS}>
            {(name) => (
              <li
                class="flex min-w-0 flex-1 basis-0 flex-col gap-0.5 rounded-lg p-2 px-2.5 font-mono outline outline-1 outline-offset-[-0.5px] outline-hairline transition-[outline-color] duration-[160ms] ease-out data-[current=true]:outline-ink max-[400px]:p-2"
                data-deployment={name}
                data-status={status(name)}
                data-current={name === "d_129" ? "true" : undefined}
              >
                <span class="text-[12px] leading-[1.2] font-bold whitespace-nowrap text-ink">
                  Update {name.slice(2)}
                </span>
                <span class="text-[11.5px] leading-[1.2] whitespace-nowrap text-ink-muted">
                  {status(name)}
                </span>
              </li>
            )}
          </For>
        </ol>
      </div>
    </article>
  );
}
