import { Effect, Exit, Scope } from "effect";
import type { CronSchedulerStop } from "./cron.js";

/** Grace period for requests and background work before they are interrupted. */
export const SHUTDOWN_DEADLINE_MS = 10_000;

/**
 * Hard cap for the whole graceful path. It sits above the deadline so the
 * graceful path can finish first, and below the compose stop grace period so
 * the process reports the failed shutdown instead of being SIGKILLed.
 */
export const SHUTDOWN_FORCE_EXIT_MS = SHUTDOWN_DEADLINE_MS + 5_000;

/** Background work that can be drained up to a deadline and then interrupted. */
export type Drainable = {
  readonly drain: (deadlineMs: number) => Promise<"drained" | "interrupted">;
};

export type ShutdownOptions = {
  readonly signal: string;
  readonly serverClosed: Promise<void>;
  readonly requestScope: Scope.Closeable;
  readonly backgroundTasks: Drainable;
  readonly apiBackgroundTasks?: Drainable;
  readonly stopCron: CronSchedulerStop;
  readonly deadlineMs?: number;
  /** Test seam; defaults to the wall clock. */
  readonly now?: () => number;
  readonly log?: (message: string) => void;
  readonly warn?: (message: string) => void;
  readonly error?: (message: string, cause: unknown) => void;
};

/**
 * Stop accepting work, drain what is already tracked and close the API request
 * scope.
 *
 * Returns the exit code instead of exiting: a failed drain or scope close is
 * logged and reported as a failed shutdown, so an operator cannot mistake it
 * for a clean stop.
 */
export const shutdown = async ({
  signal,
  serverClosed,
  requestScope,
  backgroundTasks,
  apiBackgroundTasks,
  stopCron,
  deadlineMs = SHUTDOWN_DEADLINE_MS,
  now = Date.now,
  log = console.log,
  warn = console.warn,
  error = console.error,
}: ShutdownOptions): Promise<number> => {
  log(`mattrax self-host: ${signal} received, shutting down`);

  stopCron();

  const deadline = now() + deadlineMs;
  const remaining = (): number => Math.max(0, deadline - now());
  let cancelDeadline: (() => void) | undefined;

  try {
    const deadlineReached = new Promise<"deadline">((resolve) => {
      const timer = setTimeout(() => resolve("deadline"), remaining());
      timer.unref();
      cancelDeadline = () => clearTimeout(timer);
    });

    const drained = Promise.all([
      serverClosed,
      backgroundTasks.drain(remaining()),
      apiBackgroundTasks?.drain(remaining()),
      stopCron.idle(),
    ]).then((results) => ({ kind: "drained" as const, results }));

    const outcome = await Promise.race([drained, deadlineReached]);

    if (outcome === "deadline")
      warn("mattrax self-host: shutdown deadline reached; interrupting outstanding requests");
    else if (outcome.results.some((result) => result === "interrupted"))
      warn("mattrax self-host: background work exceeded the shutdown deadline");

    // Request fibers own their open responses, so `server.close()` cannot
    // finish while one is hung. Close the scope before waiting on the server:
    // on the deadline path this interrupts the request instead of letting it
    // block shutdown until the process is killed.
    await Effect.runPromise(Scope.close(requestScope, Exit.void));

    return 0;
  } catch (error_) {
    error("mattrax self-host: shutdown failed", error_);

    return 1;
  } finally {
    cancelDeadline?.();
  }
};
