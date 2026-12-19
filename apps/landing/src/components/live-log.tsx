import { createSignal, For } from "solid-js";
import {
  createSequence,
  inView,
  onDocumentVisibility,
  onReducedMotionChange,
} from "~/lib/motion";

type LineKind = "state" | "cmd" | "drift";

type LogLine = {
  time: string;
  device: string;
  kind: LineKind;
  message: string;
  opacity: number;
};

const STORY: LogLine[] = [
  {
    time: "10:42:41",
    device: "tablet-04",
    kind: "state",
    message: "cameraDisabled want=true have=false",
    opacity: 0.55,
  },
  {
    time: "10:42:43",
    device: "tablet-04",
    kind: "cmd",
    message: "policy delivered · awaiting ack",
    opacity: 0.6,
  },
  {
    time: "10:42:47",
    device: "tablet-04",
    kind: "state",
    message: "cameraDisabled want=true have=true ✓",
    opacity: 0.75,
  },
  {
    time: "10:42:52",
    device: "FIN-LT-0193",
    kind: "cmd",
    message: "lock queued by sam@acme.com",
    opacity: 0.8,
  },
  {
    time: "10:42:53",
    device: "FIN-LT-0193",
    kind: "cmd",
    message: "lock delivered → acked → completed ✓",
    opacity: 0.9,
  },
  {
    time: "10:43:05",
    device: "mias-mba",
    kind: "drift",
    message: "offline 9d · last seen sydney",
    opacity: 0.95,
  },
  {
    time: "10:43:20",
    device: "tablet-07",
    kind: "state",
    message: "in sync · 14/14 settings ✓",
    opacity: 1,
  },
];

type Counter = {
  key: string;
  label: string;
  base: string;
  resolved: string;
  tick: boolean;
};

const COUNTERS: Counter[] = [
  { key: "devices", label: "devices", base: "1,284", resolved: "1,284", tick: false },
  { key: "in-sync", label: "in sync", base: "1,271", resolved: "1,272", tick: true },
  { key: "converging", label: "converging", base: "11", resolved: "10", tick: true },
  { key: "drifted", label: "drifted", base: "2", resolved: "2", tick: false },
];

/**
 * Hero live console. Decorative product illustration with one real control:
 * the live indicator doubles as a pause/resume button (WCAG 2.2.2), and the
 * streaming lines and counters are hidden from assistive tech.
 *
 * The resting markup is the designed final frame. With motion allowed, a
 * scripted loop streams the story in every ~1.5s and ticks the counters when
 * tablet-04 resolves. It pauses while offscreen, in a hidden tab, or when the
 * visitor pauses it. Under reduced motion it stays on the static frame.
 */
export default function LiveLog() {
  let card: HTMLDivElement | undefined;

  const [lines, setLines] = createSignal<LogLine[]>(STORY);
  const [resolved, setResolved] = createSignal(false);
  const [clearing, setClearing] = createSignal(false);
  const [userPaused, setUserPaused] = createSignal(false);
  const [cardVisible, setCardVisible] = createSignal(true);
  const [tabVisible, setTabVisible] = createSignal(true);

  const paused = () => userPaused() || !cardVisible() || !tabVisible();
  // Read synchronously by the sequence; the signal only drives the button label.
  let pausedByUser = false;

  const controller = createSequence(
    [
      { delay: 1800, run: () => setClearing(true) },
      {
        delay: 320,
        run: () => {
          setClearing(false);
          setLines([]);
          setResolved(false);
        },
      },
      { delay: 480, run: () => setLines(STORY.slice(0, 1)) },
      { delay: 1500, run: () => setLines(STORY.slice(0, 2)) },
      {
        delay: 1500,
        run: () => {
          setLines(STORY.slice(0, 3));
          setResolved(true);
        },
      },
      { delay: 1500, run: () => setLines(STORY.slice(0, 4)) },
      { delay: 1500, run: () => setLines(STORY.slice(0, 5)) },
      { delay: 1500, run: () => setLines(STORY.slice(0, 6)) },
      { delay: 1500, run: () => setLines(STORY.slice(0, 7)) },
    ],
    {
      element: () => card,
      loop: true,
      blocked: () => pausedByUser,
      setup: () => {
        const el = card;
        if (!el || typeof window === "undefined" || typeof document === "undefined") return;

        const stopInView = inView(el, (visible) => setCardVisible(visible));
        const stopVisibility = onDocumentVisibility((visible) => setTabVisible(visible));
        const stopMotionPreference = onReducedMotionChange((reduced) => {
          if (reduced) {
            controller.stop();
            resetStatic();
          } else {
            controller.start();
          }
        });

        let spotFrame = 0;
        let spotX = 0;
        let spotY = 0;
        const finePointer =
          typeof window.matchMedia === "function" &&
          window.matchMedia("(hover: hover) and (pointer: fine)").matches;
        const onPointerMove = (event: PointerEvent) => {
          if (event.pointerType !== "mouse") return;
          spotX = event.clientX;
          spotY = event.clientY;
          if (spotFrame !== 0) return;
          spotFrame = requestAnimationFrame(() => {
            spotFrame = 0;
            const rect = el.getBoundingClientRect();
            el.style.setProperty("--live-x", `${spotX - rect.left}px`);
            el.style.setProperty("--live-y", `${spotY - rect.top}px`);
          });
        };
        if (finePointer) el.addEventListener("pointermove", onPointerMove, { passive: true });

        return () => {
          stopInView();
          stopVisibility();
          stopMotionPreference();
          el.removeEventListener("pointermove", onPointerMove);
          if (spotFrame !== 0) cancelAnimationFrame(spotFrame);
        };
      },
    },
  );

  const resetStatic = () => {
    pausedByUser = false;
    setClearing(false);
    setLines(STORY);
    setResolved(false);
    setUserPaused(false);
  };

  const togglePause = () => {
    pausedByUser = !pausedByUser;
    setUserPaused(pausedByUser);
    controller.refresh();
  };

  return (
    <div
      ref={(el) => {
        card = el;
      }}
      class="live-card flex w-full min-w-0 flex-col"
      data-anim="live-log"
      data-paused={paused() ? "true" : "false"}
      role="group"
      aria-label="Live device log"
    >
      <div class="live-head flex items-center justify-between gap-3 border-b border-[#1f1f1f] px-4 sm:px-5">
        <span
          class="font-mono text-[12.5px] leading-none whitespace-nowrap text-[#8a8a8a]"
          aria-hidden="true"
        >
          $ mttx devices watch
        </span>
        <button
          type="button"
          class="live-toggle focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-white"
          aria-label={userPaused() ? "Resume live console animation" : "Pause live console animation"}
          onClick={togglePause}
        >
          <span
            class="live-dot size-[7px] shrink-0 rounded-full bg-[#fafafa]"
            data-anim="live-dot"
            aria-hidden="true"
          />
          <span class="font-mono text-[12px] leading-none text-[#fafafa]" aria-hidden="true">
            {userPaused() ? "paused" : "live"}
          </span>
        </button>
      </div>

      <div class="live-body px-4 py-5 sm:px-5" data-log-body aria-hidden="true">
        <ol class="live-list" data-log-lines data-clearing={clearing() ? "true" : "false"}>
          <For each={lines()}>
            {(line) => (
              <li
                class="live-line is-new"
                data-kind={line.kind}
                style={{ "--line-opacity": line.opacity }}
              >
                <span class="live-time">{line.time}</span>
                <span class="live-device">{line.device}</span>
                <span class="live-kind">{line.kind}</span>
                <span class="live-message">{line.message}</span>
              </li>
            )}
          </For>

          <li class="live-cursor-line" data-cursor-line>
            <span class="live-cursor-prompt">›</span>
            <span class="live-cursor" data-anim="cursor" />
          </li>
        </ol>
      </div>

      <div
        class="flex flex-wrap items-center gap-x-5 gap-y-2 border-t border-[#1f1f1f] px-4 py-4 sm:gap-x-7 sm:px-5"
        data-anim="fleet-counters"
        aria-hidden="true"
      >
        <For each={COUNTERS}>
          {(counter) => (
            <span
              class={[
                "live-counter flex items-baseline gap-1.5 font-mono text-[12.5px] leading-none whitespace-nowrap",
                { "is-ticking": resolved() && counter.tick },
              ]}
            >
              <span class="live-counter-value font-bold text-[#fafafa]" data-counter={counter.key}>
                {resolved() ? counter.resolved : counter.base}
              </span>
              <span class="text-[#8a8a8a]">{counter.label}</span>
            </span>
          )}
        </For>
      </div>
    </div>
  );
}
