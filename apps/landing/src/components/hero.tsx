import { GET_STARTED_URL } from "~/site/links";
import { prefersReducedMotion } from "~/motion/motion";
import { PillButton } from "./button";
import CommitFlow from "./commit-flow";

const enterStyle = (index: number) => ({ "--enter-index": index });

const heroEnterClass =
  "motion-safe:[[data-navigated]_&]:animate-matt-reveal motion-safe:[[data-navigated]_&]:[animation-delay:calc(60ms_+_var(--enter-index,0)*75ms)]";

function scrollToBento(event: MouseEvent) {
  if (typeof window === "undefined" || typeof document === "undefined") return;
  const target = document.getElementById("bento");
  if (!target) return;

  event.preventDefault();
  target.scrollIntoView({
    behavior: prefersReducedMotion() ? "auto" : "smooth",
    block: "start",
  });

  const heading = document.getElementById("bento-title");
  if (heading) {
    if (!heading.hasAttribute("tabindex")) heading.setAttribute("tabindex", "-1");
    heading.focus({ preventScroll: true });
  }
}

export default function Hero() {
  return (
    <section
      aria-labelledby="hero-title"
      class="shell flex flex-col items-start gap-10 pb-16 pt-9 sm:gap-12 sm:pt-12 xl:flex-row xl:items-center xl:gap-14 xl:pb-[88px] xl:pt-[72px]"
    >
      <div class="flex w-full max-w-[600px] flex-col items-start gap-[26px] xl:w-[600px] xl:max-w-none xl:shrink-0">
        <h1
          id="hero-title"
          class={`font-mono text-[clamp(2.375rem,0.9rem_+_5.1vw,4.25rem)] leading-none font-bold tracking-[-0.044em] text-ink ${heroEnterClass}`}
          style={enterStyle(0)}
        >
          MDM without
          <br />
          surprises.
        </h1>

        <p
          class={`max-w-[600px] text-[16px] leading-[25px] text-ink-muted sm:text-[17px] sm:leading-[26px] ${heroEnterClass}`}
          style={enterStyle(1)}
        >
          Mattrax is open-source device management for IT teams. See what a change will do before it
          goes out, know which devices have it, and undo it in one step. Settings live in Git, so
          every change is reviewed first.
        </p>

        <div
          class={`flex flex-wrap items-center gap-x-5 gap-y-2 pt-1.5 ${heroEnterClass}`}
          style={enterStyle(2)}
        >
          <PillButton href={GET_STARTED_URL} arrow disabled tooltip="Launching soon">
            Get Started
          </PillButton>
          <a
            href="#bento"
            target="_self"
            onClick={scrollToBento}
            class="group inline-flex min-h-11 touch-manipulation items-center gap-1.5 rounded-sm text-[15px] leading-none text-ink-muted outline-none transition-colors duration-150 ease-out hover:text-ink active:text-ink focus-visible:outline-2 focus-visible:outline-offset-4 focus-visible:outline-ink"
          >
            See how it works
            <span
              aria-hidden="true"
              class="inline-block transition-transform duration-150 ease-out motion-safe:group-hover:translate-y-0.5 motion-safe:group-active:translate-y-0.5"
            >
              ↓
            </span>
          </a>
        </div>
      </div>

      <div
        class="@container w-full min-w-0 max-w-[720px] xl:max-w-none xl:flex-1"
        style={enterStyle(3)}
      >
        <CommitFlow />
      </div>
    </section>
  );
}
