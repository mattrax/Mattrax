import { Check } from "@mattrax/ui";
import { Show } from "solid-js";
import { faqStructuredData } from "~/lib/site";
import { PrimaryCta } from "./marketing";

const contactHref = "mailto:hello@mattrax.app?subject=Mattrax%20Enterprise";

const cloudFeatures = [
  "Apple, Windows and Android",
  "Dashboard, REST API and webhooks",
  "Free plan for pilots",
  "Community support",
];

const enterpriseFeatures = [
  "Security review support",
  "Migration planning",
  "Priority support",
  "Self-hosted licensing",
];

function Features(props: { items: readonly string[] }) {
  return (
    <ul class="lp-feature-list">
      {props.items.map((item) => (
        <li>
          <Check class="size-3.5" aria-hidden="true" />
          {item}
        </li>
      ))}
    </ul>
  );
}

export function Pricing() {
  return (
    <section id="pricing" class="lp-sec" aria-labelledby="pricing-title">
      <div class="lp-wrap">
        <div class="lp-heading">
          <h2 id="pricing-title">Free during alpha.</h2>
          <p>Custom pricing when procurement, security review or self-hosting arrives.</p>
        </div>

        <div class="lp-cards lp-cards-2">
          <article class="lp-card">
            <p class="lp-card-meta">Cloud</p>
            <p class="lp-price">
              <strong>Free</strong>
              <span>during alpha</span>
            </p>
            <p>Hosted MDM for pilots and small teams.</p>
            <Features items={cloudFeatures} />
            <div class="lp-card-foot">
              <PrimaryCta />
            </div>
          </article>

          <article class="lp-card">
            <p class="lp-card-meta">Enterprise</p>
            <p class="lp-price">
              <strong>Custom</strong>
            </p>
            <p>For procurement, security review and larger fleets.</p>
            <Features items={enterpriseFeatures} />
            <div class="lp-card-foot">
              <a href={contactHref} class="lp-btn lp-btn-line">
                Contact us
              </a>
            </div>
          </article>
        </div>

        <p class="lp-note">
          Alpha means best-effort support, nightly backups with up to a day of potential loss, and
          APIs that can still change. Read{" "}
          <a href="/docs/getting-started/alpha" target="_self">
            what alpha means
          </a>{" "}
          before you rely on it in production.
        </p>
      </div>
    </section>
  );
}

type FaqItem = {
  readonly question: string;
  readonly answer: string;
  readonly link?: { readonly href: string; readonly label: string };
};

export const FAQ_ITEMS: readonly FaqItem[] = [
  {
    question: "Do devices have to re-enroll to move from Jamf, Intune, Kandji, Mosyle or Addigy?",
    answer:
      "Yes. MDM identity is bound to the previous vendor, so devices enroll again: Apple through ABM reassignment, Windows through Autopilot or a fresh enrollment, Android after a factory reset. It is a re-enrollment project, not a data import. The migration guides cover what can be preserved, coexistence and a ring-based cutover.",
    link: { href: "/docs/migration/", label: "Migration guides" },
  },
  {
    question: "Does Mattrax replace Intune compliance or Conditional Access?",
    answer:
      "No. Mattrax derives device health from enrollment state, declaration failures, disk pressure, FileVault and battery condition. It is not a compliance policy engine and does not integrate with Conditional Access. If access depends on Intune compliance, keep Intune for that decision.",
  },
  {
    question: "Is Android ready for production?",
    answer:
      "Not yet. Android Enterprise is implemented, but signup, Pub/Sub, enrollment, policy convergence and commands have not been validated against real managed devices in this repository. Treat it as preview and pilot before production.",
    link: { href: "/docs/platforms/android/", label: "Android platform docs" },
  },
  {
    question: "Can we self-host it?",
    answer:
      "Yes. One Node container, MySQL 8.4 and an HTTPS reverse proxy. Object storage is a local volume, so back up the database and that volume. Cloud and self-hosted run the same product; the source is AGPL-3.0.",
    link: { href: "/docs/operations/self-hosting", label: "Self-hosting guide" },
  },
  {
    question: "How does SSO and user provisioning work?",
    answer:
      "Entra ID OIDC for single sign-on, with SCIM 2.0 and Entra directory sync for users and groups. SAML is not implemented. Passkeys are the primary credential; a tenant can require MFA for every role, including read-only.",
  },
  {
    question: "How do we know what is actually validated?",
    answer:
      "The production readiness page separates implemented and hardened from fixture-tested and not yet validated on real hardware. It is a status page, not a sales page.",
    link: {
      href: "/docs/reference/production-readiness",
      label: "Production readiness",
    },
  },
];

const faqJson = JSON.stringify(faqStructuredData(FAQ_ITEMS)).replaceAll("<", String.raw`<`);

export function Faq() {
  return (
    <section id="faq" class="lp-sec" aria-labelledby="faq-title">
      <div class="lp-wrap">
        <div class="lp-heading">
          <h2 id="faq-title">Straight answers.</h2>
          <p>If something is preview or not implemented, the docs say so. So does this page.</p>
        </div>

        <dl class="lp-faq">
          {FAQ_ITEMS.map((item) => (
            <div class="lp-faq-row">
              <dt>{item.question}</dt>
              <dd>
                {item.answer}
                <Show when={item.link}>
                  {(link) => (
                    <>
                      <br />
                      <a href={link().href} target="_self">
                        {link().label} →
                      </a>
                    </>
                  )}
                </Show>
              </dd>
            </div>
          ))}
        </dl>

        <script type="application/ld+json">{faqJson}</script>
      </div>
    </section>
  );
}

export function Coda() {
  return (
    <section class="lp-sec" aria-labelledby="coda-title">
      <div class="lp-wrap lp-coda">
        <h2 class="lp-display" id="coda-title">
          A fleet you can explain.
        </h2>
        <p>
          Create a tenant, enroll one device and deploy a baseline policy. Bring the compliance,
          migration and security questions; we'll answer them directly.
        </p>
        <div class="lp-actions">
          <PrimaryCta />
          <a
            href="mailto:hello@mattrax.app?subject=Mattrax%20for%20our%20fleet"
            class="lp-btn lp-btn-line"
          >
            Talk to us
          </a>
        </div>
      </div>
    </section>
  );
}
