import { createMemo } from "solid-js";
import { CheckIcon } from "../icons";
import { createTilePlayer } from "./player";

const CONTEXT_LINES = [
  "type: android",
  "groups: [front-desk]",
  "payload:",
  "  encryptionPolicy: ENABLED",
] as const;

const ADDED_LINES = ["+ cameraDisabled: true", "+ passwordMinLength: 8"] as const;

const TYPE_START = 250;
const CHAR_MS = 26;
const TOTAL_CHARS = ADDED_LINES.reduce((total, line) => total + line.length, 0);
const TYPE_END = TYPE_START + TOTAL_CHARS * CHAR_MS;
const VALIDATE_AT = TYPE_END + 140;
const DURATION = 2100;

export default function ConfigTile() {
  const player = createTilePlayer(DURATION);

  const typedCount = createMemo(() => {
    const time = player.time();
    if (time < TYPE_START) return 0;
    return Math.min(TOTAL_CHARS, Math.floor((time - TYPE_START) / CHAR_MS));
  });

  const typedLine = (index: 0 | 1) => {
    const count = typedCount();
    const firstLength = ADDED_LINES[0].length;
    if (index === 0) return ADDED_LINES[0].slice(0, Math.min(count, firstLength));
    return ADDED_LINES[1].slice(0, Math.max(0, count - firstLength));
  };

  const typing = createMemo(() => {
    const time = player.time();
    return time >= TYPE_START && typedCount() < TOTAL_CHARS;
  });

  const typingLine = createMemo<0 | 1>(() =>
    typedCount() < ADDED_LINES[0].length ? 0 : 1,
  );

  const validated = createMemo(() => player.time() >= VALIDATE_AT);

  return (
    <article
      class="bt-tile bt-tile--config reveal"
      data-tile="config"
      tabindex="0"
      ref={player.ref}
      aria-labelledby="bento-config-title"
    >
      <p class="bt-kicker">Checks &amp; review</p>
      <h3 id="bento-config-title" class="bt-title">
        Catch mistakes before they ship.
      </h3>
      <p class="bt-body">
        Every change is checked for errors and risky settings, then approved by your team before
        it reaches a device.
      </p>

      <div class="bt-yaml" data-anim="yaml-typing">
        <code>
          {CONTEXT_LINES.map((line) => (
            <span class="bt-yaml-line">{line}</span>
          ))}

          <span class="bt-yaml-line bt-yaml-added" data-yaml-line="added">
            {typedLine(0)}
            {typing() && typingLine() === 0 ? (
              <span class="bt-type-caret" aria-hidden="true" />
            ) : null}
          </span>
          <span class="bt-yaml-line bt-yaml-added" data-yaml-line="added">
            {typedLine(1)}
            {typing() && typingLine() === 1 ? (
              <span class="bt-type-caret" aria-hidden="true" />
            ) : null}
          </span>
        </code>
      </div>

      <p class="bt-validate" data-anim="validate-badge" data-visible={validated() ? "true" : "false"}>
        <CheckIcon class="bt-icon" />
        <span>All checks passed</span>
      </p>
    </article>
  );
}
