import { createMemo, For } from "solid-js";
import { createTilePlayer } from "./player";

const TOTAL_DEVICES = 1284;
const COUNT_START = 250;
const COUNT_END = 2050;
const PROMOTE_AT = 2350;
const DURATION = 2700;

const DEPLOYMENTS = ["d_127", "d_128", "d_129"] as const;

const easeOutCubic = (value: number) => 1 - (1 - value) ** 3;

const formatCount = (value: number) => String(value).replace(/\B(?=(\d{3})+(?!\d))/g, ",");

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
    if (name === "d_127") return "prev";
    if (name === "d_128") return promoted() ? "previous" : "live";
    return promoted() ? "live" : "rolling";
  };

  return (
    <article
      class="bt-tile bt-tile--rollout reveal"
      data-tile="rollout"
      tabindex="0"
      ref={player.ref}
      aria-labelledby="bento-rollout-title"
    >
      <p class="bt-kicker">Review &amp; roll back</p>
      <h3 id="bento-rollout-title" class="bt-title">
        Approve, roll out, undo.
      </h3>
      <p class="bt-body">
        Deployments are immutable, so rolling back is rolling out the previous one.
      </p>

      <div class="bt-rollout" data-anim="rollout-progress">
        <div class="bt-rollout-head">
          <span class="bt-rollout-name" data-rollout-name>
            {promoted() ? "d_129 live" : "d_129 rolling out"}
          </span>
          <span class="bt-rollout-count" data-rollout-count>
            {formatCount(count())} / 1,284
          </span>
        </div>

        <div
          class="bt-rollout-track"
          role="progressbar"
          aria-label="Deployment rollout progress"
          aria-valuemin={0}
          aria-valuemax={TOTAL_DEVICES}
          aria-valuenow={count()}
        >
          <div
            class="bt-rollout-fill"
            data-rollout-fill
            style={{ transform: `scaleX(${progress()})` }}
          />
        </div>

        <ol class="bt-deployments" aria-label="Deployment history">
          <For each={DEPLOYMENTS}>
            {(name) => (
              <li
                class="bt-deployment"
                data-deployment={name}
                data-status={status(name)}
                data-current={name === "d_129" ? "true" : undefined}
              >
                <span class="bt-deploy-name">{name}</span>
                <span class="bt-deploy-status">{status(name)}</span>
              </li>
            )}
          </For>
        </ol>
      </div>
    </article>
  );
}
