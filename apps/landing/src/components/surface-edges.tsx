import { onCleanup, onSettled } from "solid-js";

const DARK_SURFACE_SELECTOR = "[data-surface='dark']";

/**
 * Fixed strips at the top and bottom viewport edges.
 *
 * Safari 26 samples fixed/sticky elements touching an edge to colour the
 * status bar and address bar, and otherwise lets page content scroll visibly
 * beneath them. Keeping opaque strips in place from first paint, coloured to
 * match the section currently at each edge, gives both bars a stable surface.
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
      const viewportHeight = window.innerHeight;
      // Match Safari's edge sampling point: 4px inside each viewport edge.
      const topProbe = 4;
      const bottomProbe = viewportHeight - 4;
      const topDark = surfaces.some((surface) => {
        const rect = surface.getBoundingClientRect();
        return rect.top <= topProbe && rect.bottom > topProbe;
      });
      const bottomDark = surfaces.some((surface) => {
        const rect = surface.getBoundingClientRect();
        return rect.top <= bottomProbe && rect.bottom > bottomProbe;
      });

      if (topDark) root.dataset.edgeTop = "dark";
      else delete root.dataset.edgeTop;
      if (bottomDark) root.dataset.edgeBottom = "dark";
      else delete root.dataset.edgeBottom;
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
      delete root.dataset.edgeBottom;
    };
  });

  onCleanup(() => cleanup?.());

  return (
    <>
      <div class="surface-edge surface-edge-top" aria-hidden="true" />
      <div class="surface-edge surface-edge-bottom" aria-hidden="true" />
    </>
  );
}
