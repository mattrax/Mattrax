import { GET_STARTED_URL } from "~/lib/links";
import { prefersReducedMotion } from "~/lib/motion";
import { PillButton } from "./button";
import LiveLog from "./live-log";
import "./hero/hero.css";

const enterStyle = (index: number) => ({ "--enter-index": index });

export default function Hero() {
  const scrollToBento = (event: MouseEvent) => {
    if (typeof window === "undefined" || typeof document === "undefined") return;
    const target = document.getElementById("bento");
    if (!target) return;

    event.preventDefault();
    target.scrollIntoView({
      behavior: prefersReducedMotion() ? "auto" : "smooth",
      block: "start",
    });
    window.history.replaceState(null, "", "#bento");

    const heading = document.getElementById("bento-title");
    if (heading) {
      if (!heading.hasAttribute("tabindex")) heading.setAttribute("tabindex", "-1");
      heading.focus({ preventScroll: true });
    }
  };

  return (
    <section
      aria-labelledby="hero-title"
      class="shell flex flex-col items-start gap-10 pb-16 pt-9 sm:gap-12 sm:pt-12 xl:flex-row xl:items-center xl:gap-14 xl:pb-[88px] xl:pt-[72px]"
    >
      <div class="flex w-full max-w-[600px] flex-col items-start gap-[26px] xl:w-[600px] xl:max-w-none xl:shrink-0">
        <div
          class="hero-enter inline-flex items-center gap-2 rounded-full px-3 py-1.5 outline outline-1 outline-offset-[-0.5px] outline-hairline"
          style={enterStyle(0)}
          data-anim="launch-pulse"
        >
          <span class="inline-flex size-[7px] shrink-0" aria-hidden="true">
            <span class="hero-pulse block size-full rounded-full bg-ink" />
          </span>
          <span class="font-mono text-[12.5px] leading-none whitespace-nowrap text-muted">
            Launching soon
          </span>
        </div>

        <h1 id="hero-title" class="hero-title hero-enter" style={enterStyle(1)}>
          Your fleet,
          <br />
          observable
          <br />
          and in Git.
        </h1>

        <p
          class="hero-enter max-w-[600px] text-[16px] leading-[25px] text-muted sm:text-[17px] sm:leading-[26px]"
          style={enterStyle(2)}
        >
          Open-source device management for Windows, Apple and Android. Configuration lives in Git,
          every change is reviewed, and every device tells you exactly what state it's in.
        </p>

        <div
          class="hero-enter flex flex-wrap items-center gap-x-5 gap-y-2 pt-1.5"
          style={enterStyle(3)}
        >
          <PillButton href={GET_STARTED_URL} arrow>
            Get Started
          </PillButton>
          <a
            href="#bento"
            target="_self"
            onClick={scrollToBento}
            class="group inline-flex min-h-11 touch-manipulation items-center gap-1.5 rounded-sm text-[15px] leading-none text-muted outline-none transition-colors duration-150 ease-out hover:text-ink active:text-ink focus-visible:outline-2 focus-visible:outline-offset-4 focus-visible:outline-ink"
          >
            See it in action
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
        class="hero-enter w-full min-w-0 max-w-[720px] xl:max-w-none xl:flex-1"
        style={enterStyle(4)}
      >
        <LiveLog />
      </div>
    </section>
  );
}
