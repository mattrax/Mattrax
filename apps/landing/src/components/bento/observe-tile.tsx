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
      <p class="bt-kicker">Device status</p>
      <h3 id="bento-observe-title" class="bt-title">
        See where every device stands.
      </h3>
      <p class="bt-body">What each device should have, what it has and why the two differ.</p>

      <div
        class="bt-table-scroll"
        role="region"
        aria-label="Settings on tablet-04"
        tabindex="0"
      >
        <table class="bt-state-table">
          <caption class="bt-sr-only">Expected and actual settings on tablet-04</caption>
          <colgroup>
            <col />
            <col />
            <col />
            <col />
          </colgroup>
          <thead>
            <tr>
              <th scope="col">Setting</th>
              <th scope="col">Expected</th>
              <th scope="col">Actual</th>
              <th scope="col">Status</th>
            </tr>
          </thead>
          <tbody>
            <tr class="bt-state-row" data-setting="encryptionPolicy">
              <th scope="row">Encryption</th>
              <td class="bt-state-cell">On</td>
              <td class="bt-state-cell">On</td>
              <td class="bt-state-cell">✓ applied</td>
            </tr>

            <tr
              class="bt-state-row"
              data-setting="cameraDisabled"
              data-anim="converging-row"
              data-active={cameraApplied() ? undefined : "true"}
            >
              <th scope="row">Camera</th>
              <td class="bt-state-cell">Off</td>
              <td
                class={["bt-state-cell", { "bt-state-strong": !cameraApplied() }]}
                data-field="reported"
              >
                {cameraApplied() ? "Off" : "On"}
              </td>
              <td
                class={["bt-state-cell", { "bt-state-strong": !cameraApplied() }]}
                data-field="status"
              >
                {cameraApplied() ? "✓ applied" : "◐ applying"}
              </td>
            </tr>

            <tr
              class="bt-state-row"
              data-setting="passwordMinLength"
              data-anim="queued-row"
              data-active={queuedStep() === 1 ? "true" : undefined}
            >
              <th scope="row">Min. password</th>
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
                  ? "○ waiting"
                  : queuedStep() === 1
                    ? "◐ applying"
                    : "✓ applied"}
              </td>
            </tr>

            <tr class="bt-state-row" data-setting="os_version">
              <th scope="row">Android version</th>
              <td class="bt-state-cell">13+</td>
              <td class="bt-state-cell">14</td>
              <td class="bt-state-cell">✓ meets rule</td>
            </tr>
          </tbody>
        </table>
      </div>
    </article>
  );
}
