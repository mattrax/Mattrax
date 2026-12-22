import { onCleanup, onSettled } from "solid-js";
import { BOOK_CALL_URL, GET_STARTED_URL } from "~/lib/links";
import watermark from "~/assets/mattrax-white.webp";
import { PillButton } from "./button";

const SCROLL_DRIVEN_SUPPORT = "(animation-timeline: view()) and (animation-range: entry)";
// Matches `view-timeline-inset: 0 5rem` on .watermark-stage in app.css.
const WATERMARK_INSET = 80;

export default function Cta() {
  let sectionEl: HTMLElement | undefined;
  let stageEl: HTMLDivElement | undefined;
  let cleanupFallback: (() => void) | undefined;

  onSettled(() => {
    if (typeof window === "undefined" || typeof document === "undefined") return;
    if (typeof CSS === "undefined" || typeof CSS.supports !== "function") return;
    if (CSS.supports(SCROLL_DRIVEN_SUPPORT)) return;
    if (window.matchMedia("(prefers-reduced-motion: reduce)").matches) return;
    if (typeof IntersectionObserver === "undefined") return;

    const section = sectionEl;
    const stage = stageEl;
    if (!section || !stage) return;

    section.dataset.watermarkFallback = "true";

    const update = (top: number, timelineBottom: number) => {
      const distance = Math.max(stage.offsetHeight, 1);
      const progress = Math.min(1, Math.max(0, (timelineBottom - top) / distance));
      stage.style.setProperty("--watermark-progress", progress.toFixed(4));
    };

    // Match the view timeline's bottom inset so the fallback is delayed by the
    // same amount as the CSS scroll-driven version.
    const insetMargin = `0px 0px -${WATERMARK_INSET}px 0px`;
    const timelineBottom = () => window.innerHeight - WATERMARK_INSET;

    // The stage is at least 120px tall, so 2% thresholds give the fallback a
    // smooth ramp without a scroll listener.
    const thresholds = Array.from({ length: 51 }, (_, index) => index / 50);
    const observer = new IntersectionObserver(
      (entries) => {
        for (const entry of entries) {
          const bottom = entry.rootBounds?.bottom ?? timelineBottom();
          update(entry.boundingClientRect.top, bottom);
        }
      },
      { threshold: thresholds, rootMargin: insetMargin },
    );
    observer.observe(stage);

    const sync = () => {
      update(stage.getBoundingClientRect().top, timelineBottom());
    };
    sync();
    window.addEventListener("resize", sync, { passive: true });

    cleanupFallback = () => {
      observer.disconnect();
      window.removeEventListener("resize", sync);
      delete section.dataset.watermarkFallback;
    };
  });

  onCleanup(() => cleanupFallback?.());

  return (
    <section
      ref={(element) => {
        sectionEl = element;
      }}
      aria-labelledby="cta-title"
      class="cta-section relative isolate z-41 bg-ink pt-20 text-white sm:pt-24 lg:pt-[120px]"
    >
      <div class="edge-strip edge-strip-dark" aria-hidden="true" />
      <div class="shell flex flex-col items-center gap-6 text-center">
        <h2 id="cta-title" class="cta-headline reveal">
          Change with confidence.
        </h2>
        <p class="reveal max-w-[520px] text-[18px] leading-[28px] text-[#a3a3a3]">
          Bring your devices to Mattrax.
          <br /> Know where every change stands.
        </p>
        <div class="reveal flex flex-col items-center gap-4">
          <PillButton href={GET_STARTED_URL} variant="light" arrow disabled tooltip="Launching soon">
            Get Started
          </PillButton>
          <a
            href={BOOK_CALL_URL}
            target="_blank"
            rel="noopener noreferrer"
            class="inline-flex min-h-11 touch-manipulation items-center rounded-sm text-[15px] text-[#a3a3a3] underline-offset-4 outline-none transition-colors duration-150 ease-out hover:text-white hover:underline focus-visible:outline-2 focus-visible:outline-offset-4 focus-visible:outline-white"
          >
            Or book a call with us →
          </a>
        </div>
      </div>

      <div class="shell relative mt-6 flex justify-center" aria-hidden="true">
        <div
          ref={(element) => {
            stageEl = element;
          }}
          class="watermark-stage"
        >
          <div class="watermark-rise">
            <img
              src={watermark}
              alt=""
              width="922"
              height="142"
              class="watermark block h-auto w-full select-none"
              loading="lazy"
              decoding="async"
              draggable={false}
            />
            <span class="watermark-sheen">
              <span class="watermark-sheen-beam" />
            </span>
          </div>
        </div>
      </div>
    </section>
  );
}
