import { Cause, Effect, Exit, Option, Scope } from "effect";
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
  readonly drain: (deadlineMs: number) => Effect.Effect<"drained" | "interrupted">;
};

export type ShutdownOptions = {
  readonly signal: string;
  readonly serverClosed: Effect.Effect<void>;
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
 * scope -- one Effect with a single deadline.
 *
 * The API delivery queue is drained through `apiBackgroundTasks`: every accepted
 * job registers a `waitUntil` promise, so the background-task collector is the
 * delivery drain path. The queue's runtime scope is process-lifetime and is not
 * closed here, because its own shutdown grace period is longer than this
 * deadline and `ManagedRuntime.dispose` cannot be interrupted mid-drain.
 *
 * Returns the exit code instead of exiting: a failed drain or scope close is
 * logged and reported as a failed shutdown, so an operator cannot mistake it
 * for a clean stop. Reaching the deadline is not a failure by itself: the
 * scope is still closed, which interrupts the hung requests holding the
 * listener open.
 */
export const shutdown = ({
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
}: ShutdownOptions): Effect.Effect<number> =>
  Effect.gen(function* () {
    yield* Effect.sync(() => log(`mattrax self-host: ${signal} received, shutting down`));
    yield* Effect.sync(() => stopCron());

    const startedAt = now();
    const remaining = (): number => Math.max(0, deadlineMs - (now() - startedAt));

    const drained = Effect.all([
      serverClosed,
      backgroundTasks.drain(remaining()),
      apiBackgroundTasks ? apiBackgroundTasks.drain(remaining()) : Effect.succeed(undefined),
      stopCron.idle(),
    ]);

    const outcome = yield* drained.pipe(Effect.timeoutOption(remaining()));

    if (Option.isNone(outcome))
      yield* Effect.sync(() =>
        warn("mattrax self-host: shutdown deadline reached; interrupting outstanding requests"),
      );
    else if (outcome.value.some((result) => result === "interrupted"))
      yield* Effect.sync(() =>
        warn("mattrax self-host: background work exceeded the shutdown deadline"),
      );

    // Request fibers own their open responses, so `server.close()` cannot
    // finish while one is hung. Close the scope before waiting on the server:
    // on the deadline path this interrupts the request instead of letting it
    // block shutdown until the process is killed.
    yield* Scope.close(requestScope, Exit.void);

    return 0;
  }).pipe(
    Effect.catchCauseIf(
      (cause) => !Cause.hasInterrupts(cause),
      (cause) =>
        Effect.sync(() => {
          error("mattrax self-host: shutdown failed", Cause.squash(cause));

          return 1;
        }),
    ),
  );
