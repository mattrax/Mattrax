import { Effect, Exit, Scope } from "effect";
import type { CronSchedulerStop } from "./cron.js";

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
  deadlineMs = 10_000,
  now = Date.now,
  log = console.log,
  warn = console.warn,
  error = console.error,
}: ShutdownOptions): Promise<number> => {
  log(`mattrax self-host: ${signal} received, shutting down`);

  stopCron();

  const deadline = now() + deadlineMs;
  const remaining = (): number => Math.max(0, deadline - now());

  try {
    const results = await Promise.all([
      serverClosed,
      backgroundTasks.drain(remaining()),
      apiBackgroundTasks?.drain(remaining()),
      stopCron.idle(),
    ]);

    if (results.some((result) => result === "interrupted"))
      warn("mattrax self-host: background work exceeded the shutdown deadline");

    await Effect.runPromise(Scope.close(requestScope, Exit.void));

    return 0;
  } catch (error_) {
    error("mattrax self-host: shutdown failed", error_);

    return 1;
  }
};
