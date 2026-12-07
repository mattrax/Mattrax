import { Code, Icon, TextLink } from "./marketing";
import type { CodeLine } from "./marketing";

const platforms = [
  {
    name: "Apple",
    icon: "laptop",
    tag: "macOS · iOS · iPadOS",
    body: "Signed enrollment profiles, APNs, ABM/ADE assignment, Apps & Books and DDM declarations, with legacy profiles where DDM stops.",
    href: "/docs/platforms/apple/",
  },
  {
    name: "Windows",
    icon: "monitor",
    tag: "Windows 10 · 11",
    body: "WSTEP enrollment, SyncML OMA-URI policy, Autopilot profiles and Entra ID. Devices poll; there is no push channel.",
    href: "/docs/platforms/windows/",
  },
  {
    name: "Android",
    icon: "android",
    tag: "Android Enterprise · Preview",
    body: "Android Enterprise through AMAPI: signup, QR or token enrollment, policy delivery and commands.",
    href: "/docs/platforms/android/",
  },
] as const;

export function Platforms() {
  return (
    <section id="platforms" class="lp-sec" aria-labelledby="platforms-title">
      <div class="lp-wrap">
        <div class="lp-heading">
          <h2 id="platforms-title">Native on each platform.</h2>
          <p>
            Each platform keeps its own enrollment, policy and inventory model, behind one API and
            one audit trail.
          </p>
        </div>

        <div class="lp-cards">
          {platforms.map((platform) => (
            <article class="lp-card">
              <span class="lp-tile">
                <Icon name={platform.icon} />
              </span>
              <h3>{platform.name}</h3>
              <p class="lp-card-meta">{platform.tag}</p>
              <p>{platform.body}</p>
              <div class="lp-card-foot">
                <TextLink href={platform.href}>Platform docs</TextLink>
              </div>
            </article>
          ))}
        </div>

        <p class="lp-note">
          <b>Preview note.</b> Android is implemented and fixture-tested, but has not been validated
          against real managed devices yet. Pilot before production.
        </p>
      </div>
    </section>
  );
}

export function WaysIn() {
  return (
    <section class="lp-sec" aria-labelledby="ways-title">
      <div class="lp-wrap">
        <div class="lp-heading">
          <h2 id="ways-title">From one device to the whole fleet.</h2>
          <p>Three ways in, depending on where you are starting from.</p>
        </div>

        <div class="lp-cards">
          <article class="lp-card">
            <span class="lp-tile">
              <Icon name="cloud" />
            </span>
            <h3>Start in the cloud</h3>
            <p>
              Create a tenant, enroll one device and deploy a baseline policy. Free during alpha.
            </p>
            <div class="lp-card-foot">
              <TextLink href="/register">Create a tenant</TextLink>
            </div>
          </article>

          <article class="lp-card">
            <span class="lp-tile">
              <Icon name="move" />
            </span>
            <h3>Move from another MDM</h3>
            <p>Ring-based guides for re-enrolling a fleet, and what carries over.</p>
            <div class="lp-runs">
              <a href="/docs/migration/jamf" target="_self">
                Jamf Pro<span>guide</span>
              </a>
              <a href="/docs/migration/intune" target="_self">
                Microsoft Intune<span>guide</span>
              </a>
              <a href="/docs/migration/other-mdms" target="_self">
                Kandji, Mosyle, Addigy<span>guide</span>
              </a>
            </div>
          </article>

          <article class="lp-card">
            <span class="lp-tile">
              <Icon name="server" />
            </span>
            <h3>Run it yourself</h3>
            <p>The same product on your infrastructure, licensed per enrolled device.</p>
            <div class="lp-card-foot">
              <code class="lp-chip-code">Node · MySQL 8.4 · HTTPS proxy</code>
              <TextLink href="/docs/operations/self-hosting">Self-hosting guide</TextLink>
            </div>
          </article>
        </div>
      </div>
    </section>
  );
}

const apiExample: readonly CodeLine[] = [
  [["tok-com", "# the first ten devices in a tenant"]],
  [
    ["tok-fn", "curl"],
    ["", " -s \\"],
  ],
  [
    ["", "  "],
    ["tok-str", '"$MATTRAX_URL/api/v1/tenants/$TENANT/devices/search?limit=10"'],
    ["", " \\"],
  ],
  [
    ["", "  "],
    ["tok-kw", "-H"],
    ["", " "],
    ["tok-str", '"Authorization: Bearer $MATTRAX_TOKEN"'],
  ],
];

export function Api() {
  return (
    <section class="lp-sec" aria-labelledby="api-title">
      <div class="lp-wrap lp-split">
        <div>
          <h2 class="lp-display" id="api-title">
            Automate the fleet from the API.
          </h2>
          <p>
            The dashboard, REST API and webhooks share one model. Script enrollment, policy and
            inventory from CI or your own tools, and generate clients from the OpenAPI spec.
          </p>
          <div class="lp-actions">
            <a href="/docs/api/" target="_self" class="lp-btn lp-btn-line">
              Read the API reference
            </a>
          </div>
        </div>

        <figure class="lp-code-card">
          <figcaption class="lp-pane-head">devices.sh</figcaption>
          <Code lines={apiExample} />
        </figure>
      </div>
    </section>
  );
}
