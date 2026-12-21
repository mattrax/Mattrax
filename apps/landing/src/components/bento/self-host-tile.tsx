import { createMemo, createSignal, onSettled, Show } from "solid-js";
import { CheckIcon, CopyIcon, XIcon } from "../icons";
import { createTilePlayer } from "./player";

const SWEEP_MS = 950;
const SWEEP_DURATION = 1100;

const COPY_COMMAND_ATTRIBUTES = {
  command: "--copy",
  commandfor: "self-host-cmd",
} as unknown as Record<string, string>;

type Feedback = { kind: "copied" | "failed"; message: string };

export default function SelfHostTile() {
  const player = createTilePlayer(SWEEP_DURATION);
  const sweepStyle = createMemo(() => {
    const progress = Math.min(1, Math.max(0, player.time() / SWEEP_MS));
    const eased = 1 - (1 - progress) ** 3;
    return {
      transform: `translateX(${-100 + 200 * eased}%)`,
      opacity: progress >= 1 ? "0" : String(Math.sin(Math.PI * progress)),
    };
  });

  const [feedback, setFeedback] = createSignal<Feedback | null>(null);

  let button: HTMLButtonElement | undefined;
  let timer: ReturnType<typeof setTimeout> | undefined;
  let lastMessage = "";

  const report = (ok: boolean) => {
    if (!button) return;
    if (timer !== undefined) clearTimeout(timer);

    button.removeAttribute("data-copied");
    button.removeAttribute("data-failed");

    let message = ok ? "Copied" : "Copy failed";
    if (message === lastMessage) message += "\u00A0";
    lastMessage = message;

    button.setAttribute(ok ? "data-copied" : "data-failed", "");
    setFeedback({ kind: ok ? "copied" : "failed", message });

    timer = setTimeout(() => {
      timer = undefined;
      button?.removeAttribute("data-copied");
      button?.removeAttribute("data-failed");
      setFeedback(null);
    }, 2000);
  };

  const copy = async () => {
    const target = document.getElementById("self-host-cmd");
    const text =
      target?.querySelector("[data-copy-text]")?.textContent?.trim() ??
      target?.textContent?.replace(/^\$\s*/, "").trim();
    if (!text) return;
    try {
      await navigator.clipboard.writeText(text);
      report(true);
    } catch {
      report(false);
    }
  };

  onSettled(() => {
    if (typeof window === "undefined" || typeof document === "undefined") return;
    const ownButton = button;
    if (!ownButton) return;

    const ownsSource = (source: Element | null | undefined) =>
      source === ownButton ||
      (source instanceof Element &&
        source.closest("button[data-copy-command='self-host']") === ownButton);

    if ("CommandEvent" in window) {
      const onCommand = (event: Event) => {
        const commandEvent = event as Event & {
          command?: string;
          source?: Element | null;
        };
        if (commandEvent.command !== "--copy") return;
        if (!ownsSource(commandEvent.source)) return;
        void copy();
      };
      document.addEventListener("command", onCommand, true);
      return () => {
        document.removeEventListener("command", onCommand, true);
        if (timer !== undefined) clearTimeout(timer);
      };
    }

    const onClick = (event: MouseEvent) => {
      if (event.defaultPrevented) return;
      const target = event.target instanceof Element ? event.target : null;
      if (!ownsSource(target)) return;
      void copy();
    };
    document.addEventListener("click", onClick);
    return () => {
      document.removeEventListener("click", onClick);
      if (timer !== undefined) clearTimeout(timer);
    };
  });

  return (
    <article
      class="bt-tile bt-tile--self-host reveal"
      data-tile="self-host"
      tabindex="0"
      ref={player.ref}
      aria-labelledby="bento-self-host-title"
    >
      <p class="bt-kicker">Self-hosted or cloud</p>
      <h3 id="bento-self-host-title" class="bt-title">
        Run it on your own server.
      </h3>
      <p class="bt-body">One binary with no required services. Or let us run it for you.</p>

      <div class="bt-command-wrap">
        <div class="bt-command-box">
          <code id="self-host-cmd" class="bt-command-code">
            <span class="bt-prompt" aria-hidden="true">{"$ "}</span>
            <span data-copy-text>mattrax serve</span>
          </code>
          <button
            type="button"
            ref={button}
            {...COPY_COMMAND_ATTRIBUTES}
            data-copy-command="self-host"
            aria-label="Copy mattrax serve command"
            class="bt-copy-button"
          >
            <Show
              when={feedback()?.kind === "copied"}
              fallback={
                <Show
                  when={feedback()?.kind === "failed"}
                  fallback={<CopyIcon class="bt-icon" />}
                >
                  <XIcon class="bt-icon" />
                </Show>
              }
            >
              <CheckIcon class="bt-icon" />
            </Show>
          </button>
          <span class="bt-command-sweep" aria-hidden="true" style={sweepStyle()} />
        </div>

        <span
          role="status"
          class="bt-copy-tip"
          data-visible={feedback() ? "true" : undefined}
          data-kind={feedback()?.kind}
        >
          {feedback()?.message ?? ""}
        </span>
      </div>
    </article>
  );
}
