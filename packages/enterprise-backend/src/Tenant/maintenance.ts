import { Cause, Effect } from "effect";
import type { HttpClient } from "effect/http";
import type { Db, R2 } from "@mattrax/enterprise-core";
import { ALL_MAINTENANCE_SWEEPS } from "./sweeps/index.ts";
import { EMPTY_MAINTENANCE_RESULT } from "./sweeps/types.ts";
import type {
  MaintenanceOptions,
  MaintenanceResult,
  MaintenanceSweepContext,
  MaintenanceSweepDefinition,
} from "./sweeps/types.ts";

export * from "./sweeps/index.ts";

type MutableMaintenanceResult = {
  -readonly [Key in keyof MaintenanceResult]: MaintenanceResult[Key];
};

export type MaintenanceRunConfig = {
  /**
   * Ordered sweep subset to run. Defaults to the standard daily set. Pass only
   * the sweeps a deployment's dependencies support; each sweep is also exported
   * individually for its own schedule.
   */
  readonly sweeps?: ReadonlyArray<MaintenanceSweepDefinition>;
};

/**
 * Compose maintenance sweeps and merge their counters.
 *
 * The orchestrator deliberately owns no sweep logic: it fixes one clock and one
 * shared context for the run, executes the supplied sweeps in order and folds
 * each result over the zero-filled `MaintenanceResult`.
 *
 * A sweep that fails is logged and contributes no counters, so the remaining
 * sweeps still run: this is the only place several of them run (retention,
 * outbox delivery, billing usage and so on), every sweep is idempotent, and the
 * next run retries the failed one. A cancelled run still propagates
 * interruption.
 */
export const runMaintenanceSweeps = (
  sweeps: ReadonlyArray<MaintenanceSweepDefinition>,
  options: MaintenanceOptions = {},
): Effect.Effect<MaintenanceResult, unknown, Db | R2 | HttpClient.HttpClient> =>
  Effect.gen(function* () {
    // One clock for the whole run: a date-bucket sweep and the retention
    // sweeps must agree on "now" even if the run crosses midnight.
    const now = options.now ?? new Date();
    const context: MaintenanceSweepContext = {
      now,
      serverCertificateState: null,
      serverCertificateObserved: false,
    };
    // One mutable accumulator; readonly is a public contract, not an internal
    // one, and Object.assign avoids re-creating the 55-counter object per sweep.
    const result: MutableMaintenanceResult = { ...EMPTY_MAINTENANCE_RESULT };

    for (const sweep of sweeps) {
      const part = yield* sweep
        .run({ ...options, now }, context)
        .pipe(
          // A stable span name per sweep keeps the aggregate daily span
          // readable without leaking tenant data into a metric label.
          Effect.withSpan(`maintenance.${sweep.name}`),
          // One failing sweep must not skip every later one. Each counter is
          // reported as zero for this run and the sweep is retried next time;
          // interruption (a cancelled run) still propagates.
          Effect.catchCauseIf(
            (cause) => !Cause.hasInterrupts(cause),
            (cause) =>
              Effect.gen(function* () {
                yield* Effect.logWarning(
                  `Maintenance sweep ${sweep.name} failed: ${String(cause)}`,
                );

                return {} satisfies Partial<MaintenanceResult>;
              }),
          ),
        );

      Object.assign(result, part);
    }

    return result;
  });

/**
 * Idempotent scheduled maintenance shared by the Cloud Worker cron trigger and
 * any other host that owns an Enterprise database (for example a self-hosted
 * mttx deployment with the Enterprise schema).
 *
 * Every step is safe to run repeatedly: expired invitations only move from
 * `pending` to `expired`, stale devices only move from `enrolled` to
 * `unenrolled`, and the deletion cutoffs use the provided clock.
 *
 * This is the convenience wrapper over `runMaintenanceSweeps` with the full
 * standard sweep set. A deployment that only has some dependencies can call
 * the individual sweep functions directly, or pass a subset to
 * `runMaintenanceSweeps`.
 */
export const runMaintenance = (
  options: MaintenanceOptions = {},
  config: MaintenanceRunConfig = {},
): Effect.Effect<MaintenanceResult, unknown, Db | R2 | HttpClient.HttpClient> =>
  runMaintenanceSweeps(config.sweeps ?? ALL_MAINTENANCE_SWEEPS, options);
