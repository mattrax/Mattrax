import { createMemo } from "solid-js";
import { bodyClass, kickerClass, tileClass, titleClass } from "./tile";
import { createTilePlayer } from "./player";

const CAMERA_APPLIED_AT = 420;
const QUEUED_ACK_AT = 1280;
const QUEUED_APPLIED_AT = 1980;
const DURATION = 2600;

const rowClass =
  "border-b border-hairline bg-transparent [transition:background-color_480ms_ease-out] last:border-b-0 data-[active=true]:bg-tile hover:[&>*]:bg-[rgb(10_10_10/0.035)] [&>*]:px-0 [&>*]:py-[11px] [&>*]:text-left [&>*]:text-[12.5px] [&>*]:leading-[1.2] [&>*]:whitespace-nowrap [&>*]:[transition:background-color_140ms_ease-out,color_180ms_ease-out] [&>:first-child]:pr-2 [&>:first-child]:pl-4 [&>:first-child]:text-ink [&>:last-child]:pr-4";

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
      class={`${tileClass} reveal`}
      data-tile="observe"
      tabindex="0"
      ref={player.ref}
      aria-labelledby="bento-observe-title"
    >
      <p class={kickerClass}>Device status</p>
      <h3 id="bento-observe-title" class={titleClass}>
        See where every device stands.
      </h3>
      <p class={bodyClass}>What each device should have, what it has and why the two differ.</p>

      <div
        class="w-full min-w-0 overflow-x-auto overflow-y-hidden overscroll-x-contain rounded-xl bg-white outline outline-1 outline-offset-[-0.5px] outline-hairline [-webkit-overflow-scrolling:touch] [scrollbar-color:#cfcfcf_transparent] [scrollbar-width:thin] focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ink"
        role="region"
        aria-label="Settings on tablet-04"
        tabindex="0"
      >
        <table class="w-full min-w-[600px] table-fixed border-collapse text-left font-mono text-[12.5px] leading-[1.2] [&_td]:font-normal [&_th]:font-normal">
          <caption class="sr-only">Expected and actual settings on tablet-04</caption>
          <colgroup>
            <col class="w-[27%]" />
            <col class="w-[13%]" />
            <col class="w-[13%]" />
            <col />
          </colgroup>
          <thead>
            <tr class="border-b border-hairline">
              <th
                scope="col"
                class="px-0 py-[10px] text-[11.5px] leading-[1.2] whitespace-nowrap text-ink-muted first:pr-2 first:pl-4 last:pr-4"
              >
                Setting
              </th>
              <th
                scope="col"
                class="px-0 py-[10px] text-[11.5px] leading-[1.2] whitespace-nowrap text-ink-muted first:pr-2 first:pl-4 last:pr-4"
              >
                Expected
              </th>
              <th
                scope="col"
                class="px-0 py-[10px] text-[11.5px] leading-[1.2] whitespace-nowrap text-ink-muted first:pr-2 first:pl-4 last:pr-4"
              >
                Actual
              </th>
              <th
                scope="col"
                class="px-0 py-[10px] text-[11.5px] leading-[1.2] whitespace-nowrap text-ink-muted first:pr-2 first:pl-4 last:pr-4"
              >
                Status
              </th>
            </tr>
          </thead>
          <tbody>
            <tr class={rowClass} data-setting="encryptionPolicy">
              <th scope="row">Encryption</th>
              <td class="text-ink-muted">On</td>
              <td class="text-ink-muted">On</td>
              <td class="text-ink-muted">✓ applied</td>
            </tr>

            <tr
              class={rowClass}
              data-setting="cameraDisabled"
              data-anim="converging-row"
              data-active={cameraApplied() ? undefined : "true"}
            >
              <th scope="row">Camera</th>
              <td class="text-ink-muted">Off</td>
              <td
                class={!cameraApplied() ? "text-ink" : "text-ink-muted"}
                data-field="reported"
              >
                {cameraApplied() ? "Off" : "On"}
              </td>
              <td
                class={!cameraApplied() ? "text-ink" : "text-ink-muted"}
                data-field="status"
              >
                {cameraApplied() ? "✓ applied" : "◐ applying"}
              </td>
            </tr>

            <tr
              class={rowClass}
              data-setting="passwordMinLength"
              data-anim="queued-row"
              data-active={queuedStep() === 1 ? "true" : undefined}
            >
              <th scope="row">Min. password</th>
              <td class="text-ink-muted">8</td>
              <td
                class={queuedStep() < 2 ? "text-ink" : "text-ink-muted"}
                data-field="reported"
              >
                {queuedStep() === 0 ? "—" : "8"}
              </td>
              <td
                class={queuedStep() < 2 ? "text-ink" : "text-ink-muted"}
                data-field="status"
              >
                {queuedStep() === 0
                  ? "○ waiting"
                  : queuedStep() === 1
                    ? "◐ applying"
                    : "✓ applied"}
              </td>
            </tr>

            <tr class={rowClass} data-setting="os_version">
              <th scope="row">Android version</th>
              <td class="text-ink-muted">13+</td>
              <td class="text-ink-muted">14</td>
              <td class="text-ink-muted">✓ meets rule</td>
            </tr>
          </tbody>
        </table>
      </div>
    </article>
  );
}
