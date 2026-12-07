import { Button } from "@mattrax/ui";
import { createSignal } from "solid-js";
import { Code, Icon, PrimaryCta, useTicker } from "./marketing";
import type { CodeLine } from "./marketing";

const words = [
  { label: "Macs", icon: "laptop" },
  { label: "iPhones", icon: "phone" },
  { label: "Windows", icon: "monitor" },
  { label: "Android", icon: "android" },
  { label: "iPads", icon: "tablet" },
] as const;

const policy: readonly CodeLine[] = [
  [["tok-com", "# sample policy"]],
  [
    ["tok-fn", "name"],
    ["", ": "],
    ["tok-str", '"Finance baseline"'],
  ],
  [
    ["tok-fn", "targets"],
    ["", ": ["],
    ["tok-str", '"group:finance"'],
    ["", "]"],
  ],
  [],
  [
    ["tok-fn", "filevault"],
    ["", ": "],
    ["tok-kw", "required"],
  ],
  [
    ["tok-fn", "passcode"],
    ["", ":"],
  ],
  [
    ["", "  "],
    ["tok-fn", "min_length"],
    ["", ": "],
    ["tok-num", "8"],
  ],
  [
    ["tok-fn", "os_updates"],
    ["", ": "],
    ["tok-str", '"latest"'],
  ],
];

type LogRow = { readonly left: string; readonly right: string; readonly tone?: "ok" | "warn" };

const commands: ReadonlyArray<{
  readonly label: string;
  readonly command: string;
  readonly rows: readonly LogRow[];
}> = [
  {
    label: "Deploy the policy",
    command: "deploy baseline",
    rows: [
      { left: "Reception Mac", right: "applied · DDM", tone: "ok" },
      { left: "Finance Laptop", right: "applied · SyncML", tone: "ok" },
      { left: "Warehouse Handheld", right: "applied · AMAPI", tone: "ok" },
      { left: "Field Tablet", right: "waiting for check-in", tone: "warn" },
    ],
  },
  {
    label: "Ask a device why",
    command: "explain field-tablet",
    rows: [
      { left: "passcode.min_length", right: "8 ← Finance baseline" },
      { left: "filevault", right: "n/a on iPadOS" },
      { left: "last change", right: "Alex · 09:42" },
      { left: "last check-in", right: "2 min ago · APNs sent", tone: "warn" },
    ],
  },
];

export default function Hero() {
  const [word, setWord] = createSignal(0);
  const [selected, setSelected] = createSignal(0);

  const ticker = useTicker(2600, () => setWord((index) => (index + 1) % words.length));

  const wordState = (index: number) => {
    const current = word();

    if (index === current) return "current";

    return index === (current - 1 + words.length) % words.length ? "prev" : "next";
  };

  const log = () => {
    const entry = commands[selected()]!;

    return (
      <>
        <div class="lp-log-line lp-log-prompt">
          ~/fleet <b>›</b> {entry.command}
        </div>
        {entry.rows.map((row) => (
          <div class="lp-log-line lp-log-row" data-tone={row.tone}>
            <span>{row.left}</span>
            <span>{row.right}</span>
          </div>
        ))}
      </>
    );
  };

  return (
    <section ref={ticker} class="lp-wrap lp-hero" aria-labelledby="hero-title">
      <div>
        <h1 id="hero-title">
          <span class="sr-only">
            Manage Macs, iPhones, iPads, Windows and Android devices from one place.
          </span>
          <span aria-hidden="true">
            Manage{" "}
            <span class="lp-roller">
              {words.map((entry, index) => (
                <span class="lp-roller-word" data-state={wordState(index)}>
                  <Icon name={entry.icon} class="lp-roller-icon" size={24} />
                  {entry.label}
                </span>
              ))}
            </span>
            <br />
            from one place.
          </span>
        </h1>

        <p class="lp-hero-copy">
          Device management without the black box. See why a policy applied, what changed on a
          device, and who changed it, on our cloud or yours.
        </p>

        <div class="lp-actions">
          <PrimaryCta />
          <a href="/docs/" target="_self" class="lp-btn lp-btn-ghost">
            Read the docs
          </a>
        </div>

        <p class="lp-hero-note">
          Free during alpha. Open source under AGPL-3.0.{" "}
          <a href="/docs/getting-started/alpha" target="_self">
            What alpha means
          </a>
        </p>
      </div>

      <div class="lp-demo">
        <section class="lp-pane" aria-label="Sample policy">
          <header class="lp-pane-head">
            finance-baseline.yaml <span class="lp-tag">sample</span>
          </header>
          <Code lines={policy} />
        </section>

        <section class="lp-pane" aria-label="Sample fleet log" aria-live="polite">
          <div class="lp-log">{log()}</div>
        </section>

        <div class="lp-demo-cmds">
          {commands.map((entry, index) => (
            <Button
              type="button"
              variant="ghost"
              class="lp-demo-cmd"
              aria-pressed={selected() === index ? "true" : "false"}
              onClick={() => setSelected(index)}
            >
              <small>{entry.label}</small>
              <code>{entry.command}</code>
            </Button>
          ))}
        </div>
      </div>
    </section>
  );
}
