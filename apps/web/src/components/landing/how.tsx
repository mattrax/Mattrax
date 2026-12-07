import { Button } from "@mattrax/ui";
import { createSignal } from "solid-js";
import { TextLink, useTicker } from "./marketing";

const beats = [
  {
    title: "Write the policy once",
    body: "One policy model for Apple, Windows and Android, with platform specifics where they matter.",
  },
  {
    title: "Delivered natively",
    body: "DDM and profiles on Apple, SyncML on Windows, AMAPI on Android. No lowest-common-denominator agent.",
  },
  {
    title: "Every result explained",
    body: "See why a setting applied, what changed on the device, and who changed it.",
  },
];

export default function How() {
  const [beat, setBeat] = createSignal(1);
  const [pinned, setPinned] = createSignal(false);

  const ticker = useTicker(3200, () => {
    if (!pinned()) setBeat((value) => (value + 1) % beats.length);
  });

  return (
    <section id="product" class="lp-sec" aria-labelledby="how-title">
      <div class="lp-wrap">
        <div class="lp-heading">
          <h2 id="how-title">Device management you can explain.</h2>
          <p>
            Write a policy, Mattrax speaks each platform's own protocol, and the device's answer
            comes back with its reasons.
          </p>
        </div>

        <div ref={ticker} class="lp-how" data-beat={String(beat() + 1)}>
          <div
            class="lp-how-stage"
            role="img"
            aria-label="A policy is written once, Mattrax delivers it over each platform's native protocol, and the device reports back what applied and why."
          >
            <div class="lp-how-col lp-how-c1">
              <div class="lp-how-title">
                <span class="lp-how-n">1</span>Finance baseline
              </div>
              <div class="lp-how-chips">
                <div class="lp-how-chip">
                  FileVault<small>required</small>
                </div>
                <div class="lp-how-chip">
                  Passcode<small>≥ 8</small>
                </div>
                <div class="lp-how-chip">
                  OS updates<small>latest</small>
                </div>
              </div>
            </div>
            <div class="lp-how-wire lp-how-w1">
              <div class="lp-how-lit" />
            </div>
            <div class="lp-how-col lp-how-c2">
              <div class="lp-how-title">
                <span class="lp-how-n">2</span>Mattrax
              </div>
              <div class="lp-how-apis">
                <span class="lp-how-api">APNs</span>
                <span class="lp-how-api">DDM</span>
                <span class="lp-how-api">SyncML</span>
                <span class="lp-how-api">AMAPI</span>
              </div>
              <div class="lp-how-proc">
                <b>›</b> resolve for 4 devices
              </div>
            </div>
            <div class="lp-how-wire">
              <div class="lp-how-lit" />
            </div>
            <div class="lp-how-col lp-how-c3">
              <div class="lp-how-title">
                <span class="lp-how-n">3</span>Reception Mac
              </div>
              <div class="lp-how-resp">
                <span class="lp-how-wait">waiting for check-in…</span>
                <b>Applied · 3 of 3 settings</b>
                <small>Audit: who, what and why</small>
              </div>
            </div>
          </div>

          <div class="lp-how-rail">
            {beats.map((entry, index) => (
              <Button
                type="button"
                variant="ghost"
                class="lp-how-beat"
                aria-pressed={beat() === index ? "true" : "false"}
                onClick={() => {
                  setPinned(true);
                  setBeat(index);
                }}
              >
                <b>{entry.title}</b>
                {entry.body}
              </Button>
            ))}
          </div>
        </div>

        <div class="lp-proof">
          <div class="lp-proof-num">
            3<span> platforms</span>
          </div>
          <p>
            Apple, Windows and Android behind one API and one audit trail. Android is in preview.
          </p>
          <TextLink href="/docs/getting-started/#platform-support">Platform support</TextLink>
        </div>
      </div>
    </section>
  );
}
