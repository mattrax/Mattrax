import { createSignal, onSettled } from "solid-js";
import { inView, onDocumentVisibility, onReducedMotionChange } from "~/motion/motion";

export interface TilePlayer {
  ref: (element: HTMLElement) => void;
  time: () => number;
}

/**
 * Runs a scripted, time-based tile animation.
 *
 * The initial (server-rendered) state is the finished sequence (`duration`), so
 * the tile is complete without JavaScript and under reduced motion. When motion
 * is allowed it plays from 0 the first time the tile scrolls into view, pauses
 * while offscreen or when the tab is hidden, and replays when the tile is
 * hovered (fine pointers), focused from the keyboard, or tapped.
 */
export function createTilePlayer(duration: number): TilePlayer {
  const [time, setTime] = createSignal(duration);

  let element: HTMLElement | undefined;
  let elapsed = duration;
  let frame: number | undefined;
  let lastTimestamp: number | undefined;
  let inViewport = false;
  let hasPlayed = false;
  let lastReplay = -Infinity;

  const ref = (el: HTMLElement) => {
    element = el;
  };

  onSettled(() => {
    if (typeof window === "undefined" || typeof document === "undefined") return;
    const el = element;
    if (!el) return;

    let reduce = window.matchMedia?.("(prefers-reduced-motion: reduce)").matches ?? false;
    let disposed = false;

    const stopFrame = () => {
      if (frame !== undefined) {
        cancelAnimationFrame(frame);
        frame = undefined;
      }
      lastTimestamp = undefined;
    };

    const tick = (now: number) => {
      frame = undefined;
      if (disposed || reduce) return;
      if (lastTimestamp === undefined) lastTimestamp = now;
      const delta = Math.min(now - lastTimestamp, 64);
      lastTimestamp = now;
      elapsed = Math.min(duration, elapsed + delta);
      setTime(elapsed);
      if (elapsed >= duration) {
        lastTimestamp = undefined;
        return;
      }
      frame = requestAnimationFrame(tick);
    };

    const run = () => {
      if (disposed || reduce || frame !== undefined) return;
      if (document.hidden || !inViewport || elapsed >= duration) return;
      lastTimestamp = undefined;
      frame = requestAnimationFrame(tick);
    };

    const restart = () => {
      stopFrame();
      elapsed = 0;
      inViewport = true;
      setTime(0);
      run();
    };

    const replay = () => {
      if (disposed || reduce || !inViewport) return;
      const now = performance.now();
      if (now - lastReplay < 80) return;
      lastReplay = now;
      restart();
    };

    const onVisibility = (visible: boolean) => {
      if (!visible) stopFrame();
      else run();
    };

    const fineHover = window.matchMedia?.("(hover: hover) and (pointer: fine)");
    const onPointerEnter = () => {
      if (fineHover?.matches) replay();
    };
    const onFocusIn = (event: FocusEvent) => {
      const target = event.target;
      if (target instanceof Element) {
        try {
          if (!target.matches(":focus-visible")) return;
        } catch {
          // If :focus-visible cannot be evaluated, treat it as keyboard focus.
        }
      }
      replay();
    };
    const onPointerUp = (event: PointerEvent) => {
      if (event.pointerType !== "mouse") replay();
    };

    el.addEventListener("pointerenter", onPointerEnter);
    el.addEventListener("focusin", onFocusIn);
    el.addEventListener("pointerup", onPointerUp);

    const stopVisibility = onDocumentVisibility(onVisibility);
    const stopMotionPreference = onReducedMotionChange((next) => {
      reduce = next;
      if (reduce) {
        stopFrame();
        elapsed = duration;
        setTime(duration);
      } else if (inViewport && !hasPlayed) {
        hasPlayed = true;
        restart();
      } else {
        run();
      }
    });

    let stopObserving: (() => void) | undefined;
    if (typeof IntersectionObserver !== "undefined") {
      stopObserving = inView(
        el,
        (visible) => {
          inViewport = visible;
          if (!visible) {
            stopFrame();
            return;
          }
          if (reduce) return;
          if (!hasPlayed) {
            hasPlayed = true;
            restart();
          } else {
            run();
          }
        },
        { threshold: 0.4, rootMargin: "0px 0px -10% 0px" },
      );
    } else {
      inViewport = true;
      if (!reduce) {
        hasPlayed = true;
        restart();
      }
    }

    return () => {
      disposed = true;
      stopFrame();
      stopObserving?.();
      stopVisibility();
      stopMotionPreference();
      el.removeEventListener("pointerenter", onPointerEnter);
      el.removeEventListener("focusin", onFocusIn);
      el.removeEventListener("pointerup", onPointerUp);
    };
  });

  return { ref, time };
}
