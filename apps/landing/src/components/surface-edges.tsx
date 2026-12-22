import { onCleanup, onSettled } from "solid-js";

const DARK_SURFACE_SELECTOR = "[data-surface='dark']";

/**
 * A fixed strip at the top viewport edge, coloured to match the section at the
 * top, so Safari 26 tints the status bar from it instead of letting content
 * scroll visibly beneath.
 */
export default function SurfaceEdges() {
  let cleanup: (() => void) | undefined;

  onSettled(() => {
    if (typeof window === "undefined" || typeof document === "undefined") return;

    const root = document.documentElement;
    const surfaces = Array.from(document.querySelectorAll<HTMLElement>(DARK_SURFACE_SELECTOR));
    let frame = 0;

    const update = () => {
      frame = 0;
      const topProbe = 4;
      const topDark = surfaces.some((surface) => {
        const rect = surface.getBoundingClientRect();
        return rect.top <= topProbe && rect.bottom > topProbe;
      });
      if (topDark) root.dataset.edgeTop = "dark";
      else delete root.dataset.edgeTop;
    };

    const schedule = () => {
      if (frame !== 0) return;
      frame = requestAnimationFrame(update);
    };

    update();
    window.addEventListener("scroll", schedule, { passive: true });
    window.addEventListener("resize", schedule, { passive: true });
    window.visualViewport?.addEventListener("resize", schedule, { passive: true });

    let resizeObserver: ResizeObserver | undefined;
    if (typeof ResizeObserver !== "undefined") {
      resizeObserver = new ResizeObserver(schedule);
      resizeObserver.observe(document.body);
    }

    cleanup = () => {
      if (frame !== 0) cancelAnimationFrame(frame);
      window.removeEventListener("scroll", schedule);
      window.removeEventListener("resize", schedule);
      window.visualViewport?.removeEventListener("resize", schedule);
      resizeObserver?.disconnect();
      delete root.dataset.edgeTop;
    };
  });

  onCleanup(() => cleanup?.());

  return (
    <>
      <div class="surface-edge surface-edge-top" aria-hidden="true" />
    </>
  );
}
