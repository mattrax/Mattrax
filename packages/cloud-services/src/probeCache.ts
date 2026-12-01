import { Exit, Effect } from "effect";

/**
 * A tiny in-isolate memo for readiness probes.
 *
 * `/api/ready` is polled by load balancers and uptime checks. The storage probe
 * writes, reads and deletes an object, so running it on every poll is real
 * (billable) work for no extra signal. Caching the `Exit` for a short window
 * also coalesces concurrent polls in the same isolate into one probe.
 *
 * The cache is deliberately per isolate: no two Workers share it, and a new
 * isolate probes fresh. That is enough to stop a poller from continuously
 * mutating the bucket.
 *
 * Only successful exits are remembered for the window. A failed probe is a
 * cached *value* rather than a rejected promise, so it cannot poison every
 * poll for the TTL: the next poll probes again, while concurrent polls that
 * joined the same attempt observe the same result. Interrupting every caller
 * (for example a readiness deadline) abandons the in-flight probe too.
 */
export type ProbeCache = {
  get<A, E>(probe: Effect.Effect<A, E>): Effect.Effect<A, E>;
  clear(): void;
};

type CacheEntry = {
  readonly at: number;
  /** A memoized `Effect.exit`: the probe runs at most once per entry. */
  readonly run: Effect.Effect<Exit.Exit<unknown, unknown>>;
};

/** Turn a captured `Exit` back into an effect with its original outcome. */
const fromExit = <A, E>(exit: Exit.Exit<A, E>): Effect.Effect<A, E> =>
  Exit.isSuccess(exit) ? Effect.succeed(exit.value) : Effect.failCause(exit.cause);

/**
 * `Effect.cached` builds its memo cell when run, so capture it once per entry.
 * The failure hook runs inside that shared computation, so invalidation does
 * not depend on any one caller -- such as the creator -- staying alive.
 */
const memoize = <A, E>(
  probe: Effect.Effect<A, E>,
  onFailedExit: () => void,
): Effect.Effect<Exit.Exit<A, E>> =>
  Effect.runSync(
    Effect.cached(
      Effect.exit(probe).pipe(
        Effect.tap((exit) =>
          Effect.sync(() => {
            if (Exit.isFailure(exit)) onFailedExit();
          }),
        ),
      ),
    ),
  );

export const createProbeCache = (ttlMs: number, now: () => number = Date.now): ProbeCache => {
  let cached: CacheEntry | undefined;

  return {
    get<A, E>(probe: Effect.Effect<A, E>): Effect.Effect<A, E> {
      return Effect.suspend(() => {
        const at = now();

        if (cached && at - cached.at < ttlMs) {
          // Only probes created by this cache are stored, so the exit matches.
          const hit = cached as CacheEntry & { readonly run: Effect.Effect<Exit.Exit<A, E>> };

          return hit.run.pipe(Effect.flatMap((exit) => fromExit(exit)));
        }

        const entry: CacheEntry = {
          at,
          run: memoize(
            probe,
            // The shared computation owns invalidation, so a cancelled creator
            // cannot leave a failed exit pinned for the rest of the TTL.
            () => {
              if (cached === entry) cached = undefined;
            },
          ),
        };
        cached = entry;

        return entry.run.pipe(Effect.flatMap((exit) => fromExit(exit as Exit.Exit<A, E>)));
      });
    },
    clear() {
      cached = undefined;
    },
  };
};
