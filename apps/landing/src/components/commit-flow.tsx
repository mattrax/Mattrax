import { createMemo, createSignal, For, Show } from "solid-js";
import { createSequence, onReducedMotionChange } from "~/lib/motion";

type DiffKind = " " | "-" | "+";

type Scenario = {
  deployment: string;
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
    deployment: "d_142",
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
    warnings: "1 warning acknowledged",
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
    deployment: "d_143",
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
    deployment: "d_144",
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
    warnings: "2 warnings acknowledged",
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

const STEP_LABELS = ["planned", "approved", "rolling out", "complete"];

const PHASE_INDEX: Record<Phase, number> = { planned: 0, approved: 1, rolling: 2, complete: 3 };
const PHASE_LABEL: Record<Phase, string> = {
  planned: "planned",
  approved: "approved",
  rolling: "rolling out",
  complete: "complete",
};

// Resting frame: the first scenario mid-rollout. Server markup, reduced motion
// and the start of every loop all use it.
const REST = { scenario: 0, phase: "rolling" as Phase, diff: "approved" as DiffStage, cursor: 2 };

const formatCount = (value: number) => String(value).replace(/\B(?=(\d{3})+(?!\d))/g, ",");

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

  const scenario = () => SCENARIOS[scenarioIndex()]!;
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
    if (i === 2) return `wave ${wave()} of ${WAVES}`;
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

  return (
    <div
      ref={(el) => {
        stage = el;
      }}
      class="cf-stage"
      data-anim="commit-flow"
      data-clearing={clearing() ? "true" : "false"}
      data-paused={userPaused() ? "true" : "false"}
      role="group"
      aria-label="Example: a reviewed policy change rolling out to devices"
    >
      <div class="cf-diff" aria-hidden="true">
        <div class="cf-diff-head">
          <div class="cf-pr">
            <span class="cf-pr-number">#{scenario().pr}</span>
            <span class="cf-pr-title">{scenario().title}</span>
          </div>
          <div class="cf-file">
            <span>{scenario().file}</span>
            <span class="cf-file-stat">+1 −1</span>
          </div>
        </div>

        <ol class="cf-lines" data-diff={diff()}>
          <For each={scenario().lines}>
            {(line) => (
              <li class="cf-line" data-kind={line.kind}>
                <span class="cf-line-no">{line.no}</span>
                <span class="cf-line-sign">
                  {line.kind === " " ? "" : line.kind === "-" ? "−" : "+"}
                </span>
                <span class="cf-line-code" style={{ "--chars": line.code.length }}>
                  {line.code}
                </span>
              </li>
            )}
          </For>
        </ol>

        <div class="cf-review" data-approved={diff() === "approved" ? "true" : "false"}>
          <span class="cf-review-who">
            <span class="cf-avatar">{scenario().approver.charAt(0).toUpperCase()}</span>
            <span class="cf-review-label">
              {diff() === "approved" ? `${scenario().approver} approved` : "review requested"}
            </span>
          </span>
          <span class="cf-commit">{scenario().commit}</span>
        </div>
      </div>

      <ol class="cf-steps" aria-hidden="true" style={{ "--rail": PHASE_INDEX[phase()] / 3 }}>
        <For each={STEP_LABELS}>
          {(label, index) => (
            <li class="cf-step" data-state={stepState(index())}>
              <span class="cf-step-dot" />
              <span class="cf-step-text">
                <span class="cf-step-label">{label}</span>
                <Show when={stepDetail(index())}>
                  <span class="cf-step-detail">{stepDetail(index())}</span>
                </Show>
              </span>
            </li>
          )}
        </For>
      </ol>

      <div class="cf-fleet" data-phase={phase()}>
        <div class="cf-fleet-head">
          <span class="cf-target" aria-hidden="true">
            {scenario().deployment} → {scenario().group}
          </span>
          <button
            type="button"
            class="cf-toggle"
            aria-label={userPaused() ? "Resume rollout animation" : "Pause rollout animation"}
            onClick={togglePause}
          >
            <span class="cf-live-dot" aria-hidden="true" />
            <span aria-hidden="true">{userPaused() ? "paused" : PHASE_LABEL[phase()]}</span>
          </button>
        </div>

        <div class="cf-table" aria-hidden="true">
          <div class="cf-cols">
            <span class="cf-col-device">device</span>
            <span class="cf-col-os">os</span>
            <span class="cf-col-have">{scenario().key}</span>
            <span class="cf-col-state">state</span>
          </div>
          <ol class="cf-rows" data-shift={windowStart() % 2}>
            <For each={rows()}>
              {(index) => (
                <li
                  class="cf-row"
                  data-state={rowState(index)}
                  data-active={rolling() && index === cursor() ? "true" : undefined}
                >
                  <span class="cf-col-device cf-device">{device(index)[0]}</span>
                  <span class="cf-col-os cf-os">{device(index)[1]}</span>
                  <span class="cf-col-have cf-have">{haveValue(rowState(index))}</span>
                  <span class="cf-col-state cf-state">
                    <span class="cf-state-dot" />
                    {rowState(index)}
                  </span>
                </li>
              )}
            </For>
          </ol>
        </div>

        <div class="cf-progress" aria-hidden="true">
          <span class="cf-track">
            <span class="cf-fill" style={{ transform: `scaleX(${fraction()})` }} />
          </span>
          <span class="cf-count">
            <span class="cf-count-value">
              {formatCount(count())} / {formatCount(scenario().total)}
            </span>
            <span class="cf-count-pct">{Math.round(fraction() * 100)}%</span>
          </span>
        </div>
      </div>
    </div>
  );
}
