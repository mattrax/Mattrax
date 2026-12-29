import { createMemo, createSignal, For, Show } from "solid-js";
import { createSequence, onReducedMotionChange } from "~/motion/motion";

type DiffKind = " " | "-" | "+";

type Scenario = {
  group: string;
  pr: number;
  title: string;
  file: string;
  lines: { no: number; kind: DiffKind; code: string }[];
  key: string;
  from: string;
  to: string;
  approver: string;
  approvedAt: string;
  warnings: string;
  commit: string;
  total: number;
  /** Devices converged after each cursor position (0..DEVICES_PER_SCENARIO). */
  counts: number[];
  devices: [name: string, os: string][];
};

const SCENARIOS: Scenario[] = [
  {
    group: "retail-kiosks",
    pr: 214,
    title: "Lock cameras on retail kiosks",
    file: "policies/kiosk.yaml",
    lines: [
      { no: 12, kind: " ", code: "kiosk:" },
      { no: 13, kind: "-", code: "  cameraDisabled: false" },
      { no: 13, kind: "+", code: "  cameraDisabled: true" },
      { no: 14, kind: " ", code: "  screenTimeout: 5m" },
    ],
    key: "cameraDisabled",
    from: "false",
    to: "true",
    approver: "sam",
    approvedAt: "10:41",
    warnings: "1 warning reviewed",
    commit: "a3f9c1e",
    total: 240,
    counts: [0, 61, 133, 158, 181, 203, 219, 233, 240],
    devices: [
      ["kiosk-syd-001", "iPadOS 18.2"],
      ["kiosk-mel-014", "Android 15"],
      ["kiosk-mel-015", "Android 15"],
      ["kiosk-bne-007", "iPadOS 18.1"],
      ["kiosk-per-022", "Android 14"],
      ["kiosk-adl-003", "iPadOS 18.2"],
      ["kiosk-hob-011", "Android 15"],
      ["kiosk-dwn-002", "iPadOS 18.2"],
    ],
  },
  {
    group: "finance-laptops",
    pr: 215,
    title: "Require FileVault on finance laptops",
    file: "policies/finance.yaml",
    lines: [
      { no: 18, kind: " ", code: "macos:" },
      { no: 19, kind: "-", code: "  fileVault: false" },
      { no: 19, kind: "+", code: "  fileVault: true" },
      { no: 20, kind: " ", code: "  firewall: true" },
    ],
    key: "fileVault",
    from: "false",
    to: "true",
    approver: "priya",
    approvedAt: "14:08",
    warnings: "no warnings",
    commit: "7c21d04",
    total: 86,
    counts: [0, 9, 21, 34, 47, 58, 70, 79, 86],
    devices: [
      ["FIN-LT-0193", "macOS 15.2"],
      ["FIN-LT-0201", "macOS 15.2"],
      ["FIN-LT-0177", "macOS 15.1"],
      ["FIN-LT-0210", "macOS 15.2"],
      ["FIN-LT-0188", "macOS 15.1"],
      ["FIN-LT-0215", "macOS 15.2"],
      ["FIN-LT-0162", "macOS 15.2"],
      ["FIN-LT-0199", "macOS 15.1"],
    ],
  },
  {
    group: "front-desk",
    pr: 216,
    title: "Turn on BitLocker for front desk PCs",
    file: "policies/windows.yaml",
    lines: [
      { no: 7, kind: " ", code: "windows:" },
      { no: 8, kind: "-", code: "  bitLocker: false" },
      { no: 8, kind: "+", code: "  bitLocker: true" },
      { no: 9, kind: " ", code: "  screenLock: 5m" },
    ],
    key: "bitLocker",
    from: "false",
    to: "true",
    approver: "alex",
    approvedAt: "09:15",
    warnings: "2 warnings reviewed",
    commit: "e94b2a8",
    total: 58,
    counts: [0, 6, 15, 24, 31, 39, 46, 53, 58],
    devices: [
      ["desk-syd-01", "Windows 11"],
      ["desk-syd-02", "Windows 11"],
      ["desk-mel-04", "Windows 11"],
      ["desk-mel-05", "Windows 10"],
      ["desk-bne-01", "Windows 11"],
      ["desk-per-03", "Windows 11"],
      ["desk-adl-02", "Windows 10"],
      ["desk-cbr-01", "Windows 11"],
    ],
  },
];

const DEVICES_PER_SCENARIO = 8;
const VISIBLE_ROWS = 5;
const WAVES = 5;

type Phase = "planned" | "approved" | "rolling" | "complete";
type DiffStage = "pending" | "typed" | "approved";
type RowState = "applied" | "applying" | "queued";

const STEP_LABELS = ["checked", "approved", "rolling out", "done"];

const PHASE_INDEX: Record<Phase, number> = { planned: 0, approved: 1, rolling: 2, complete: 3 };
const PHASE_LABEL: Record<Phase, string> = {
  planned: "planned",
  approved: "approved",
  rolling: "rolling out",
  complete: "done",
};

const ROW_LABEL: Record<RowState, string> = {
  applied: "done",
  applying: "applying",
  queued: "waiting",
};

// Resting frame: the first scenario mid-rollout. Server markup, reduced motion
// and the start of every loop all use it.
const REST = { scenario: 0, phase: "rolling" as Phase, diff: "approved" as DiffStage, cursor: 2 };

const revealDiffClass =
  "motion-safe:animate-matt-reveal motion-safe:[animation-delay:calc(60ms_+_var(--enter-index,0)*75ms)]";
const revealStepsClass =
  "motion-safe:animate-matt-reveal motion-safe:[animation-delay:calc(135ms_+_var(--enter-index,0)*75ms)]";
const revealFleetClass =
  "motion-safe:animate-matt-reveal motion-safe:[animation-delay:calc(210ms_+_var(--enter-index,0)*75ms)]";

const clearingClass =
  "transition-opacity duration-[280ms] ease-in group-data-[clearing=true]/stage:opacity-0";

const formatCount = (value: number) => String(value).replaceAll(/\B(?=(\d{3})+(?!\d))/g, ",");

/**
 * Hero illustration: a reviewed change in Git becomes a deployment and reaches
 * devices. Decorative except for the status button, which pauses and resumes
 * the loop (WCAG 2.2.2). The markup rests on a designed frame; with motion
 * allowed a scripted loop finishes the rollout, then plays the next pull
 * request. Pauses offscreen, in a hidden tab or when the visitor pauses it.
 */
export default function CommitFlow() {
  let stage: HTMLDivElement | undefined;

  const [scenarioIndex, setScenarioIndex] = createSignal(REST.scenario);
  const [phase, setPhase] = createSignal<Phase>(REST.phase);
  const [diff, setDiff] = createSignal<DiffStage>(REST.diff);
  const [cursor, setCursor] = createSignal(REST.cursor);
  const [clearing, setClearing] = createSignal(false);
  const [userPaused, setUserPaused] = createSignal(false);
  let pausedByUser = false;

  const scenario = () => SCENARIOS[scenarioIndex()];
  const rolling = () => phase() === "rolling" || phase() === "complete";

  const count = createMemo(() => {
    if (!rolling()) return 0;
    if (phase() === "complete") return scenario().total;
    return scenario().counts[cursor()] ?? 0;
  });
  const fraction = () => count() / scenario().total;
  const wave = () => Math.min(WAVES, 1 + Math.floor(fraction() * WAVES));

  const rowState = (index: number): RowState => {
    if (!rolling()) return "queued";
    if (index < cursor()) return "applied";
    if (index <= cursor() + 1) return "applying";
    return "queued";
  };

  // Keep the active device near the middle; finished rows scroll up and out.
  const windowStart = () =>
    Math.max(0, Math.min(cursor() - 2, DEVICES_PER_SCENARIO - VISIBLE_ROWS));
  // Plain indices so rows that stay visible keep their DOM node when the
  // window shifts; only the row entering at the bottom mounts.
  const rows = createMemo(() =>
    Array.from({ length: VISIBLE_ROWS }, (_, offset) => windowStart() + offset),
  );
  const device = (index: number) => scenario().devices[index] ?? ["", ""];

  const haveValue = (state: RowState) => {
    const s = scenario();
    if (state === "applied") return `${s.to} ✓`;
    if (state === "applying") return `${s.from} → ${s.to}`;
    return s.from;
  };

  const stepState = (i: number) => {
    const active = PHASE_INDEX[phase()];
    if (i < active || phase() === "complete") return "done";
    return i === active ? "now" : "todo";
  };
  const stepDetail = (i: number) => {
    if (stepState(i) === "todo") return "";
    const s = scenario();
    if (i === 0) return s.warnings;
    if (i === 1) return `${s.approver} · ${s.approvedAt}`;
    if (i === 2) return `stage ${wave()} of ${WAVES}`;
    return `${formatCount(s.total)} devices`;
  };

  const advance = (next: number) => ({ delay: 1400, run: () => setCursor(next) });

  const controller = createSequence(
    [
      advance(3),
      advance(4),
      advance(5),
      advance(6),
      advance(7),
      advance(8),
      { delay: 1000, run: () => setPhase("complete") },
      { delay: 2400, run: () => setClearing(true) },
      {
        delay: 320,
        run: () => {
          setScenarioIndex((index) => (index + 1) % SCENARIOS.length);
          setPhase("planned");
          setDiff("pending");
          setCursor(0);
          setClearing(false);
        },
      },
      { delay: 900, run: () => setDiff("typed") },
      {
        delay: 1200,
        run: () => {
          setDiff("approved");
          setPhase("approved");
        },
      },
      { delay: 1000, run: () => setPhase("rolling") },
      { delay: 1300, run: () => setCursor(1) },
      { delay: 1300, run: () => setCursor(2) },
    ],
    {
      element: () => stage,
      loop: true,
      blocked: () => pausedByUser,
      setup: () =>
        onReducedMotionChange((reduced) => {
          if (reduced) {
            controller.stop();
            resetStatic();
          } else {
            controller.start();
          }
        }),
    },
  );

  const resetStatic = () => {
    pausedByUser = false;
    setUserPaused(false);
    setClearing(false);
    setScenarioIndex(REST.scenario);
    setPhase(REST.phase);
    setDiff(REST.diff);
    setCursor(REST.cursor);
  };

  const togglePause = () => {
    pausedByUser = !pausedByUser;
    setUserPaused(pausedByUser);
    controller.refresh();
  };

  const columnDeviceClass = "w-[112px] flex-none @max-[399px]:w-[96px]";
  const columnOsClass =
    "min-w-0 flex-1 overflow-hidden text-ellipsis @max-[479px]:hidden";
  const columnHaveClass =
    "w-[96px] flex-none overflow-hidden text-ellipsis @max-[399px]:w-[90px]";
  const columnStateClass = "w-[84px] flex-none @max-[399px]:w-[76px]";

  return (
    <div
      ref={(el) => {
        stage = el;
      }}
      class="group/stage @container relative flex min-w-0 flex-col font-mono @min-[652px]:min-h-[464px]"
      data-anim="commit-flow"
      data-clearing={clearing() ? "true" : "false"}
      data-paused={userPaused() ? "true" : "false"}
      role="group"
      aria-label="Example: a reviewed policy change rolling out to devices"
    >
      <div
        class={`relative z-[2] w-[min(100%,372px)] overflow-hidden rounded-[14px] border border-hairline bg-white shadow-[0_18px_40px_-6px_rgb(0_0_0/0.12)] ${revealDiffClass}`}
        aria-hidden="true"
      >
        <div
          class={`flex flex-col gap-[5px] border-b border-hairline bg-[#f7f7f7] px-3.5 py-3 ${clearingClass}`}
        >
          <div class="flex min-w-0 items-baseline gap-2">
            <span class="flex-none text-[12px] text-[#6e6e6e]">#{scenario().pr}</span>
            <span class="overflow-hidden text-ellipsis whitespace-nowrap font-sans text-[14px] leading-[1.3] font-semibold text-ink">
              {scenario().title}
            </span>
          </div>
          <div class="flex justify-between gap-3 text-[11.5px] leading-[1.4] text-ink-muted">
            <span>{scenario().file}</span>
            <span class="text-[#6e6e6e]">+1 −1</span>
          </div>
        </div>

        <ol
          class={`m-0 list-none py-2 text-[12px] leading-4 ${clearingClass}`}
          data-diff={diff()}
        >
          <For each={scenario().lines}>
            {(line) => {
              const pendingPlus = () => diff() === "pending" && line.kind === "+";
              const animatingType = () => diff() === "typed" && line.kind === "+";
              return (
                <li
                  class={`group/line flex gap-3 whitespace-pre px-3.5 py-1 text-ink transition-[background-color] duration-200 ease-out ${
                    line.kind === "-"
                      ? "bg-[#f2f2f2]"
                      : line.kind === "+"
                        ? pendingPlus()
                          ? "bg-transparent"
                          : "bg-ink"
                        : ""
                  }`}
                  data-kind={line.kind}
                >
                  <span
                    class={`w-[2ch] tabular-nums ${
                      line.kind === "+" ? "text-[#808080]" : "text-[#6e6e6e]"
                    } ${pendingPlus() ? "invisible" : ""}`}
                  >
                    {line.no}
                  </span>
                  <span
                    class={`w-[1ch] ${
                      line.kind === "+" ? "text-[#fafafa]" : "text-[#6e6e6e]"
                    } ${pendingPlus() ? "invisible" : ""}`}
                  >
                    {line.kind === " " ? "" : line.kind === "-" ? "−" : "+"}
                  </span>
                  <span
                    class={`${
                      line.kind === "-"
                        ? "text-[#6e6e6e]"
                        : line.kind === "+"
                          ? "text-[#fafafa]"
                          : ""
                    } ${pendingPlus() ? "invisible" : ""} ${
                      animatingType() ? "motion-safe:animate-cf-type" : ""
                    }`}
                    style={{ "--chars": line.code.length }}
                  >
                    {line.code}
                  </span>
                </li>
              );
            }}
          </For>
        </ol>

        <div
          class={`group/review flex items-center justify-between gap-3 border-t border-hairline px-3.5 py-2.5 text-[12px] leading-none ${clearingClass}`}
          data-approved={diff() === "approved" ? "true" : "false"}
        >
          <span class="inline-flex items-center gap-2 text-ink">
            <span class="inline-grid size-5 place-items-center rounded-full bg-ink font-sans text-[10.5px] font-semibold text-white transition-[background-color,color] duration-200 ease-out group-data-[approved=false]/review:bg-transparent group-data-[approved=false]/review:text-transparent group-data-[approved=false]/review:shadow-[inset_0_0_0_1px_#d4d4d4]">
              {scenario().approver.charAt(0).toUpperCase()}
            </span>
            <span class="group-data-[approved=false]/review:text-[#6e6e6e]">
              {diff() === "approved" ? `${scenario().approver} approved` : "review requested"}
            </span>
          </span>
          <span class="text-[#6e6e6e]">{scenario().commit}</span>
        </div>
      </div>

      <ol
        class={`m-0 hidden list-none p-0 after:absolute after:top-2 after:left-[5px] after:h-[186px] after:w-px after:origin-top after:bg-ink after:transition-[transform] after:duration-500 after:ease-swift after:content-[''] after:[transform:scaleY(var(--rail,0))] before:absolute before:top-2 before:left-[5px] before:h-[186px] before:w-px before:bg-[#e5e5e5] before:content-[''] @min-[652px]:absolute @min-[652px]:bottom-1.5 @min-[652px]:left-0 @min-[652px]:block @min-[652px]:w-44 ${clearingClass} ${revealStepsClass}`}
        aria-hidden="true"
        style={{ "--rail": PHASE_INDEX[phase()] / 3 }}
      >
        <For each={STEP_LABELS}>
          {(label, index) => (
            <li class="group/step flex h-[62px] gap-3 last:h-auto" data-state={stepState(index())}>
              <span
                class={`relative z-[1] mt-[2.5px] box-border size-[11px] flex-none rounded-full border border-[#d4d4d4] bg-white transition-[background-color,border-color,border-width] duration-200 ease-out group-data-[state=done]/step:border-ink group-data-[state=done]/step:bg-ink group-data-[state=now]/step:border-[3px] group-data-[state=now]/step:border-ink ${
                  !userPaused() && stepState(index()) === "now"
                    ? "motion-safe:group-data-[state=now]/step:animate-cf-ring"
                    : ""
                }`}
              />
              <span class="flex min-w-0 flex-col gap-[3px]">
                <span class="whitespace-nowrap text-[12px] leading-4 text-ink group-data-[state=now]/step:font-bold group-data-[state=todo]/step:text-[#6e6e6e]">
                  {label}
                </span>
                <Show when={stepDetail(index())}>
                  <span class="whitespace-nowrap text-[11px] leading-[14px] text-[#6e6e6e]">
                    {stepDetail(index())}
                  </span>
                </Show>
              </span>
            </li>
          )}
        </For>
      </ol>

      <div
        class={`group/fleet relative z-[1] mt-3 ml-[clamp(0px,100%_-_476px,64px)] overflow-hidden rounded-2xl bg-console text-[#fafafa] outline outline-1 outline-offset-[-0.5px] outline-[color:#1f1f1f] @min-[652px]:-mt-[71px] @min-[652px]:ml-auto @min-[652px]:w-[calc(100%_-_196px)] ${revealFleetClass}`}
        data-phase={phase()}
      >
        <div class="flex min-h-11 items-center justify-between gap-[18px] border-b border-[#1f1f1f] px-5 @min-[652px]:justify-end">
          <span
            class={`overflow-hidden text-ellipsis whitespace-nowrap text-[12px] leading-none text-[#8a8a8a] ${clearingClass}`}
            aria-hidden="true"
          >
            {scenario().group}
          </span>
          <button
            type="button"
            class="inline-flex min-h-11 min-w-11 flex-none touch-manipulation cursor-pointer items-center justify-end gap-1.5 -mr-2 rounded-lg border-0 bg-transparent px-2 py-0 text-[12px] leading-none text-[#fafafa] [font:inherit] transition-[background-color] duration-150 ease-out hover:bg-[rgb(255_255_255/0.06)] active:bg-[rgb(255_255_255/0.1)] focus-visible:outline-2 focus-visible:outline-offset-[-2px] focus-visible:outline-white"
            aria-label={userPaused() ? "Resume rollout animation" : "Pause rollout animation"}
            onClick={togglePause}
          >
            <span
              class={`size-[7px] rounded-full bg-[#fafafa] ${
                !userPaused() && phase() === "rolling" ? "motion-safe:animate-matt-pulse" : ""
              }`}
              aria-hidden="true"
            />
            <span aria-hidden="true">{userPaused() ? "paused" : PHASE_LABEL[phase()]}</span>
          </button>
        </div>

        <div
          class={`@max-[399px]:text-[12px] px-3 pb-3 text-[12.5px] leading-[17px] ${clearingClass}`}
          aria-hidden="true"
        >
          <div class="flex items-center gap-3 whitespace-nowrap px-2 pt-3.5 pb-1.5 text-[11px] leading-[14px] text-[#808080]">
            <span class={columnDeviceClass}>device</span>
            <span class={columnOsClass}>os</span>
            <span class={columnHaveClass}>{scenario().key}</span>
            <span class={columnStateClass}>status</span>
          </div>
          <ol
            class="m-0 flex list-none flex-col gap-0.5 overflow-hidden p-0 [@media(hover:hover)]:[&:has(>li:hover)>li:not(:hover)]:opacity-[0.32]"
            data-shift={windowStart() % 2}
          >
            <For each={rows()}>
              {(index) => {
                const active = () => rolling() && index === cursor();
                const shift = () =>
                  windowStart() % 2 === 0
                    ? "motion-safe:animate-cf-shift-0"
                    : "motion-safe:animate-cf-shift-1";
                return (
                  <li
                    class={`group/row flex items-center gap-3 whitespace-nowrap rounded-md px-2 py-[9px] [transition:background-color_200ms_ease-out,opacity_140ms_ease-out] data-[active=true]:bg-[#171717] ${shift()}`}
                    data-state={rowState(index)}
                    data-active={active() ? "true" : undefined}
                  >
                    <span
                      class={`${columnDeviceClass} text-[#fafafa] group-data-[state=queued]/row:text-[#808080]`}
                    >
                      {device(index)[0]}
                    </span>
                    <span class={`${columnOsClass} text-[#808080]`}>{device(index)[1]}</span>
                    <span
                      class={`${columnHaveClass} text-[#8a8a8a] transition-[color] duration-200 ease-out group-data-[state=applied]/row:text-[#fafafa] group-data-[state=queued]/row:text-[#808080]`}
                    >
                      {haveValue(rowState(index))}
                    </span>
                    <span
                      class={`${columnStateClass} inline-flex items-center gap-[7px] text-[#8a8a8a] transition-[color] duration-200 ease-out group-data-[state=applied]/row:text-[#fafafa] group-data-[state=queued]/row:text-[#808080]`}
                    >
                      <span
                        class={`box-border size-[7px] flex-none rounded-full bg-[#8a8a8a] transition-[background-color] duration-200 ease-out group-data-[state=applied]/row:bg-[#fafafa] group-data-[state=queued]/row:border group-data-[state=queued]/row:border-[#5a5a5a] group-data-[state=queued]/row:bg-transparent ${
                          active() && !userPaused() ? "motion-safe:animate-matt-pulse" : ""
                        }`}
                      />
                      {ROW_LABEL[rowState(index)]}
                    </span>
                  </li>
                );
              }}
            </For>
          </ol>
        </div>

        <div
          class={`flex items-center gap-4 border-t border-[#1f1f1f] px-5 py-[15px] text-[12.5px] leading-none ${clearingClass}`}
          aria-hidden="true"
        >
          <span class="relative h-1 flex-1 overflow-hidden rounded-[2px] bg-[#222222]">
            <span
              class="absolute inset-0 origin-left rounded-[inherit] bg-[#fafafa] [transition:transform_600ms_var(--ease-swift)]"
              style={{ transform: `scaleX(${fraction()})` }}
            />
          </span>
          <span class="inline-flex items-baseline gap-2 whitespace-nowrap tabular-nums">
            <span class="font-bold text-[#fafafa]">
              {formatCount(count())} / {formatCount(scenario().total)}
            </span>
            <span class="text-[#808080]">{Math.round(fraction() * 100)}%</span>
          </span>
        </div>
      </div>
    </div>
  );
}
