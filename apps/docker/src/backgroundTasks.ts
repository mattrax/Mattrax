import { Cause, Effect, FiberSet, Option, Scope } from "effect";

export interface BackgroundTasks {
  readonly waitUntil: (promise: Promise<unknown>) => void;
  /** Wait for all work currently tracked, including work it schedules. */
  readonly idle: () => Effect.Effect<void>;
  /** Drain until the deadline, then interrupt Effect fibers via AbortSignal. */
  readonly drain: (deadlineMs: number) => Effect.Effect<"drained" | "interrupted">;
  readonly signal: AbortSignal;
  /**
   * Track a unit of work independently for idle(), while keeping it in this
   * collector and its ancestors for shutdown draining and interruption.
   */
  readonly fork: () => BackgroundTasks;
}

/**
 * A process-lifetime `FiberSet`. Its scope is never closed: individual workers
 * are removed from the set as they finish, and the collector itself lives until
 * the process exits.
 */
export const makeFiberSet = (): FiberSet.FiberSet<unknown, unknown> =>
  Effect.runSync(
    FiberSet.make<unknown, unknown>().pipe(Effect.provideService(Scope.Scope, Scope.makeUnsafe())),
  );

/**
 * Node's replacement for Workers' waitUntil. Rejections are observed once and
 * tracked in a `FiberSet`, while the shared signal interrupts Effect programs
 * when shutdown exhausts its grace time.
 */
export const createBackgroundTasks = (
  onFailure: (operation: string, cause: unknown) => void = (operation, cause) =>
    console.error(operation, cause),
): BackgroundTasks => {
  const make = (
    controller: AbortController,
    ancestors: ReadonlyArray<FiberSet.FiberSet<unknown, unknown>> = [],
  ): BackgroundTasks => {
    const set = makeFiberSet();
    // Forked collectors are drained with every ancestor on shutdown, so nested
    // ticks cannot escape the root collector.
    const tracked = [set, ...ancestors];

    const track = (fiber: ReturnType<typeof Effect.runFork>): void => {
      for (const target of tracked) FiberSet.addUnsafe(target, fiber);
    };

    const waitUntil = (promise: Promise<unknown>): void => {
      track(
        Effect.runFork(
          Effect.promise(() => promise).pipe(
            Effect.catchCauseIf(
              (cause) => !Cause.hasInterrupts(cause),
              (cause) =>
                Effect.sync(() =>
                  onFailure("mattrax self-host: background work failed", Cause.squash(cause)),
                ),
            ),
          ),
        ),
      );
    };

    const idle = (): Effect.Effect<void> => FiberSet.awaitEmpty(set);

    const drain = (deadlineMs: number): Effect.Effect<"drained" | "interrupted"> =>
      Effect.gen(function* () {
        const outcome = yield* FiberSet.awaitEmpty(set).pipe(
          Effect.as("drained" as const),
          Effect.timeoutOption(deadlineMs),
        );

        if (Option.isSome(outcome)) return outcome.value;

        // The deadline won. Interrupt the Effect fibers that honour the shared
        // signal; work still inside a Promise is not cancellable here.
        yield* Effect.sync(() => controller.abort());

        return "interrupted" as const;
      }).pipe(
        // Shutdown's own deadline can interrupt this waiter before the drain
        // deadline fires; aborting here keeps the signal semantics identical.
        Effect.onInterrupt(() => Effect.sync(() => controller.abort())),
      );

    return {
      waitUntil,
      idle,
      drain,
      signal: controller.signal,
      fork: () => make(controller, tracked),
    };
  };

  return make(new AbortController());
};
