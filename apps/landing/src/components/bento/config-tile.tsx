import { createMemo } from "solid-js";
import { CheckIcon } from "../icons";
import { createTilePlayer } from "./player";
import { bodyClass, kickerClass, tileClass, titleClass } from "./tile";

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

const yamlLineClass =
  "block min-h-[1.45em] w-max min-w-full whitespace-pre text-ink-muted";
const yamlLineAddedClass = `${yamlLineClass} text-ink`;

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
      class={`${tileClass} reveal`}
      data-tile="config"
      tabindex="0"
      ref={player.ref}
      aria-labelledby="bento-config-title"
    >
      <p class={kickerClass}>Checks &amp; review</p>
      <h3 id="bento-config-title" class={titleClass}>
        Catch mistakes before they ship.
      </h3>
      <p class={bodyClass}>
        Every change is checked for errors and risky settings, then approved by your team before
        it reaches a device.
      </p>

      <div
        class="m-0 w-full min-w-0 overflow-x-auto overscroll-x-contain rounded-xl bg-white p-3.5 px-4 outline outline-1 outline-offset-[-0.5px] outline-hairline [scrollbar-color:#cfcfcf_transparent] [scrollbar-width:thin]"
        data-anim="yaml-typing"
      >
        <code class="flex flex-col gap-[5px] font-mono text-[12.5px] leading-[1.45]">
          {CONTEXT_LINES.map((line) => (
            <span class={yamlLineClass}>{line}</span>
          ))}

          <span class={yamlLineAddedClass} data-yaml-line="added">
            {typedLine(0)}
            {typing() && typingLine() === 0 ? (
              <span
                class="ml-0.5 inline-block h-[1.05em] w-[6px] align-[-0.16em] bg-ink motion-safe:animate-matt-blink"
                aria-hidden="true"
              />
            ) : null}
          </span>
          <span class={yamlLineAddedClass} data-yaml-line="added">
            {typedLine(1)}
            {typing() && typingLine() === 1 ? (
              <span
                class="ml-0.5 inline-block h-[1.05em] w-[6px] align-[-0.16em] bg-ink motion-safe:animate-matt-blink"
                aria-hidden="true"
              />
            ) : null}
          </span>
        </code>
      </div>

      <p
        class="m-0 flex items-center gap-2 font-mono text-[12.5px] leading-none whitespace-nowrap text-ink-muted motion-safe:[transition:opacity_260ms_ease-out,transform_320ms_var(--ease-swift)] motion-safe:data-[visible=false]:opacity-0 motion-safe:data-[visible=false]:[transform:translateY(4px)]"
        data-anim="validate-badge"
        data-visible={validated() ? "true" : "false"}
      >
        <CheckIcon class="size-3.5 flex-none text-ink" />
        <span>All checks passed</span>
      </p>
    </article>
  );
}
