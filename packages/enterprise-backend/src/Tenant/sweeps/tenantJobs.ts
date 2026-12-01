import { Effect } from "effect";
import { Db, R2 } from "@mattrax/enterprise-core";
import { cleanupTenantJobInputs, makeTenantJobHandlers } from "../jobHandlers.ts";
import { runTenantJobSweep as runTenantJobSweepCore } from "../jobs.ts";

export type TenantJobSweepOptions = {
  readonly now?: Date;
  /** Required to unseal cutover passphrases and re-seal device secrets. */
  readonly authSecret?: string;
  /** Jobs one tick may claim. */
  readonly tenantJobBatch?: number;
  readonly tenantJobConcurrency?: number;
  /** A running row with no heartbeat for this long is considered crashed. */
  readonly tenantJobStaleAfterMs?: number;
};

export type TenantJobSweepResult = {
  readonly tenantJobsClaimed: number;
  readonly tenantJobsSucceeded: number;
  readonly tenantJobsFailed: number;
  readonly tenantJobsRetried: number;
  readonly tenantJobsRecovered: number;
};

/**
 * Backstop for the process-local background delivery queue: requeue a job
 * whose isolate died, then run queued work. Because every step commits its
 * cursor, the retry resumes rather than starting the tenant again.
 */
export const runTenantJobSweep = (
  options: TenantJobSweepOptions = {},
): Effect.Effect<TenantJobSweepResult, unknown, Db | R2> =>
  Effect.gen(function* () {
    const db = yield* Db;
    const now = options.now ?? new Date();

    const result = yield* runTenantJobSweepCore(db, {
      now,
      onTerminal: cleanupTenantJobInputs,
      handlers: makeTenantJobHandlers(db, now, { authSecret: options.authSecret }),
      maxJobs: options.tenantJobBatch,
      concurrency: options.tenantJobConcurrency,
      staleAfterMs: options.tenantJobStaleAfterMs,
    });

    return {
      tenantJobsClaimed: result.claimed,
      tenantJobsSucceeded: result.succeeded,
      tenantJobsFailed: result.failed,
      tenantJobsRetried: result.retried,
      tenantJobsRecovered: result.recovered,
    };
  });
