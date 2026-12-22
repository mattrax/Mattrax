import { onSettled } from "solid-js";

/** True when the visitor asked the OS to minimise motion. Safe during SSR. */
export function prefersReducedMotion(): boolean {
  if (typeof window === "undefined" || typeof window.matchMedia !== "function") {
    return false;
  }
  return window.matchMedia("(prefers-reduced-motion: reduce)").matches;
}

/** Run `callback` whenever the visitor toggles the OS reduced-motion setting. */
export function onReducedMotionChange(callback: (reduced: boolean) => void): () => void {
  if (typeof window === "undefined" || typeof window.matchMedia !== "function") {
    return () => {};
  }
  const query = window.matchMedia("(prefers-reduced-motion: reduce)");
  const listener = (event: MediaQueryListEvent) => callback(event.matches);
  query.addEventListener?.("change", listener);
  return () => query.removeEventListener?.("change", listener);
}

/** Run `callback` whenever the tab becomes visible or hidden. */
export function onDocumentVisibility(callback: (visible: boolean) => void): () => void {
  if (typeof document === "undefined") return () => {};
  const listener = () => callback(!document.hidden);
  document.addEventListener("visibilitychange", listener);
  return () => document.removeEventListener("visibilitychange", listener);
}

export type InViewCallback = (inView: boolean, entry?: IntersectionObserverEntry) => void;

/**
 * Observe an element and invoke `callback` whenever it enters or leaves the
 * viewport. Returns a disposer; call it from `onCleanup` or an `onSettled`
 * cleanup. Pass an element that already exists (for example from inside
 * `onSettled`) when using a ref.
 *
 * Without IntersectionObserver (or during SSR) the callback runs once with
 * `true`, so callers fall back to the final state instead of staying hidden.
 */
export function inView(
  target: Element | null | undefined,
  callback: InViewCallback,
  options: IntersectionObserverInit = {},
): () => void {
  if (typeof window === "undefined" || typeof IntersectionObserver === "undefined") {
    callback(true);
    return () => {};
  }
  if (!target) return () => {};

  let last: boolean | null = null;
  const observer = new IntersectionObserver(
    (entries) => {
      for (const entry of entries) {
        const next = entry.isIntersecting;
        if (next === last) continue;
        last = next;
        callback(next, entry);
      }
    },
    { threshold: 0, ...options },
  );

  observer.observe(target);
  return () => observer.disconnect();
}

/**
 * Reveal every `.reveal` element when it scrolls into view. Setup waits for
 * the load event, when the browser restores the scroll position on reload, and
 * elements already on screen then are left as rendered. Offscreen elements
 * stay hidden until they enter the viewport. Under reduced motion (or without
 * IntersectionObserver) the elements keep their final, visible state. Returns
 * a cleanup.
 */
export function revealOnScroll(): () => void {
  if (
    typeof window === "undefined" ||
    typeof document === "undefined" ||
    prefersReducedMotion() ||
    typeof IntersectionObserver === "undefined"
  ) {
    return () => {};
  }

  const elements = Array.from(document.querySelectorAll<HTMLElement>(".reveal"));
  if (elements.length === 0) return () => {};

  let frame = 0;
  let stopMotionPreference: (() => void) | undefined;
  const observer = new IntersectionObserver(
    (entries) => {
      for (const entry of entries) {
        if (!entry.isIntersecting) continue;
        const element = entry.target as HTMLElement;
        element.dataset.reveal = "visible";
        observer.unobserve(element);
      }
    },
    { threshold: 0.15, rootMargin: "0px 0px -8% 0px" },
  );

  const start = () => {
    frame = requestAnimationFrame(() => {
      frame = 0;
      const pending = elements.filter((element) => {
        const rect = element.getBoundingClientRect();
        return rect.bottom <= 0 || rect.top >= window.innerHeight;
      });
      for (const element of pending) {
        element.dataset.reveal = "pending";
        observer.observe(element);
      }
      stopMotionPreference = onReducedMotionChange((reduced) => {
        if (!reduced) return;
        for (const element of pending) element.dataset.reveal = "visible";
        observer.disconnect();
      });
    });
  };

  if (document.readyState === "complete") start();
  else window.addEventListener("load", start, { once: true });

  return () => {
    window.removeEventListener("load", start);
    if (frame !== 0) cancelAnimationFrame(frame);
    stopMotionPreference?.();
    observer.disconnect();
  };
}

export interface SequenceStep {
  /** Milliseconds to wait after the previous step starts before running this one. */
  delay?: number;
  run: () => void;
}

export interface SequenceOptions {
  /** Pause while this element is outside the viewport (and resume when it returns). */
  element?: Element | (() => Element | null | undefined) | null;
  /** Restart from step zero after the last step finishes. Defaults to false. */
  loop?: boolean;
  /** Start automatically once mounted (default true). */
  autoplay?: boolean;
  /** Extra reason to stay paused, e.g. a user-controlled pause button. */
  blocked?: () => boolean;
  /** Extra DOM setup run inside the same `onSettled` pass; may return a cleanup. */
  setup?: (controller: SequenceController) => void | (() => void);
}

export interface SequenceController {
  start: () => void;
  pause: () => void;
  resume: () => void;
  stop: () => void;
  /** Re-check visibility, document state and `blocked` after any of them change. */
  refresh: () => void;
  readonly running: () => boolean;
}

/**
 * Run a sequence of timed steps while the tab is visible and, when an element
 * is provided, while that element is on screen. Pauses when hidden, offscreen
 * or blocked, and cleans up its timers, listeners and observer when the
 * component unmounts.
 *
 * Call from a component body (it registers `onCleanup` and waits for
 * `onSettled` before resolving a ref) and keep the static markup at the
 * sequence's final state: with reduced motion requested the sequence never
 * starts.
 */
export function createSequence(
  steps: SequenceStep[],
  options: SequenceOptions = {},
): SequenceController {
  const noop: SequenceController = {
    start: () => {},
    pause: () => {},
    resume: () => {},
    stop: () => {},
    refresh: () => {},
    running: () => false,
  };

  if (typeof window === "undefined" || typeof document === "undefined" || steps.length === 0) {
    // Solid's hydration ids are owner-tree child indices, so server and client
    // must register the same lifecycle hooks even when nothing runs on the server.
    onSettled(() => {});
    return noop;
  }

  let started = false;
  let paused = false;
  let index = 0;
  let remaining = 0;
  let timer: ReturnType<typeof setTimeout> | undefined;
  let dueAt = 0;
  let disposed = false;
  let onScreen = true;
  let removeVisibilityListener: (() => void) | undefined;
  let stopObserving: (() => void) | undefined;

  const resolveElement = () =>
    typeof options.element === "function" ? options.element() : options.element;

  const allowed = () =>
    !document.hidden && onScreen && !(options.blocked?.() ?? false);

  const clearTimer = () => {
    if (timer !== undefined) {
      clearTimeout(timer);
      timer = undefined;
    }
  };

  const schedule = () => {
    if (disposed || !started || prefersReducedMotion() || !allowed()) return;
    clearTimer();
    paused = false;
    dueAt = performance.now() + remaining;
    timer = setTimeout(() => {
      timer = undefined;
      if (!started || paused || disposed) return;
      const step = steps[index];
      index += 1;
      if (step) step.run();
      if (index >= steps.length) {
        if (options.loop) {
          index = 0;
          remaining = steps[0]?.delay ?? 0;
          if (allowed()) schedule();
          else paused = true;
        } else {
          started = false;
          remaining = 0;
          paused = false;
        }
        return;
      }
      remaining = steps[index]?.delay ?? 0;
      if (allowed()) schedule();
      else paused = true;
    }, Math.max(0, remaining));
  };

  const pause = () => {
    if (!started || paused) return;
    clearTimer();
    remaining = Math.max(0, dueAt - performance.now());
    paused = true;
  };

  const resume = () => {
    if (!started || !paused || !allowed() || disposed) return;
    schedule();
  };

  const refresh = () => {
    if (!started) return;
    if (allowed()) resume();
    else pause();
  };

  const start = () => {
    if (disposed || started || prefersReducedMotion()) return;
    started = true;
    paused = false;
    index = 0;
    remaining = steps[0]?.delay ?? 0;
    if (allowed()) schedule();
    else paused = true;
  };

  const stop = () => {
    clearTimer();
    started = false;
    paused = false;
    index = 0;
    remaining = 0;
  };

  const controller: SequenceController = {
    start,
    pause,
    resume,
    stop,
    refresh,
    running: () => started && !paused,
  };

  onSettled(() => {
    if (disposed) return;

    removeVisibilityListener = onDocumentVisibility(() => refresh());

    const element = resolveElement();
    if (element) {
      onScreen = false;
      stopObserving = inView(
        element,
        (visible) => {
          onScreen = visible;
          refresh();
        },
        { threshold: 0.2, rootMargin: "0px 0px -5% 0px" },
      );
    }

    const cleanup = options.setup?.(controller);

    if (options.autoplay !== false && !prefersReducedMotion()) start();

    return () => {
      disposed = true;
      clearTimer();
      stopObserving?.();
      removeVisibilityListener?.();
      if (typeof cleanup === "function") cleanup();
    };
  });

  return controller;
}
