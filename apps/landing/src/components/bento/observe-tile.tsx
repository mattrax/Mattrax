import { createMemo } from "solid-js";
import { createTilePlayer } from "./player";

const CAMERA_APPLIED_AT = 420;
const QUEUED_ACK_AT = 1280;
const QUEUED_APPLIED_AT = 1980;
const DURATION = 2600;

export default function ObserveTile() {
  const player = createTilePlayer(DURATION);

  const cameraApplied = createMemo(() => player.time() >= CAMERA_APPLIED_AT);
  const queuedStep = createMemo(() => {
    const time = player.time();
    if (time >= QUEUED_APPLIED_AT) return 2;
    if (time >= QUEUED_ACK_AT) return 1;
    return 0;
  });

  return (
    <article
      class="bt-tile bt-tile--observe reveal"
      data-tile="observe"
      tabindex="0"
      ref={player.ref}
      aria-labelledby="bento-observe-title"
    >
      <p class="bt-kicker">Observability</p>
      <h3 id="bento-observe-title" class="bt-title">
        See what each device should have, has, and why they differ.
      </h3>

      <div
        class="bt-table-scroll"
        role="region"
        aria-label="Device state for tablet-04"
        tabindex="0"
      >
        <table class="bt-state-table">
          <caption class="bt-sr-only">Desired and reported state for tablet-04</caption>
          <colgroup>
            <col />
            <col />
            <col />
            <col />
          </colgroup>
          <thead>
            <tr>
              <th scope="col">Setting</th>
              <th scope="col">Desired</th>
              <th scope="col">Reported</th>
              <th scope="col">Status</th>
            </tr>
          </thead>
          <tbody>
            <tr class="bt-state-row" data-setting="encryptionPolicy">
              <th scope="row">encryptionPolicy</th>
              <td class="bt-state-cell">ENABLED</td>
              <td class="bt-state-cell">ENABLED</td>
              <td class="bt-state-cell">✓ applied</td>
            </tr>

            <tr
              class="bt-state-row"
              data-setting="cameraDisabled"
              data-anim="converging-row"
              data-active={cameraApplied() ? undefined : "true"}
            >
              <th scope="row">cameraDisabled</th>
              <td class="bt-state-cell">true</td>
              <td
                class={["bt-state-cell", { "bt-state-strong": !cameraApplied() }]}
                data-field="reported"
              >
                {cameraApplied() ? "true" : "false"}
              </td>
              <td
                class={["bt-state-cell", { "bt-state-strong": !cameraApplied() }]}
                data-field="status"
              >
                {cameraApplied() ? "✓ applied" : "◐ awaiting ack"}
              </td>
            </tr>

            <tr
              class="bt-state-row"
              data-setting="passwordMinLength"
              data-anim="queued-row"
              data-active={queuedStep() === 1 ? "true" : undefined}
            >
              <th scope="row">passwordMinLength</th>
              <td class="bt-state-cell">8</td>
              <td
                class={["bt-state-cell", { "bt-state-strong": queuedStep() < 2 }]}
                data-field="reported"
              >
                {queuedStep() === 0 ? "—" : "8"}
              </td>
              <td
                class={["bt-state-cell", { "bt-state-strong": queuedStep() < 2 }]}
                data-field="status"
              >
                {queuedStep() === 0
                  ? "○ queued"
                  : queuedStep() === 1
                    ? "◐ awaiting ack"
                    : "✓ applied"}
              </td>
            </tr>

            <tr class="bt-state-row" data-setting="os_version">
              <th scope="row">os_version</th>
              <td class="bt-state-cell">≥ 13</td>
              <td class="bt-state-cell">14</td>
              <td class="bt-state-cell">✓ condition met</td>
            </tr>
          </tbody>
        </table>
      </div>
    </article>
  );
}
