import { Cause, Data, Effect } from "effect";

/**
 * Readiness probes.
 *
 * Liveness (`/api/health`) must stay cheap: it proves the Worker is running but
 * says nothing about dependencies. Readiness (`/api/ready`) proves the three
 * dependencies a request actually needs:
 *
 * - `database`: a cheap `SELECT 1` through the existing Db layer.
 * - `storage`: put + head + delete of a probe object, so a missing binding, a
 *   read-only bucket/volume or a broken R2 token fails before traffic arrives.
 * - `mailer`: the transport is configured, or the deployment explicitly opted
 *   out of email (`skipped`), which reports as degraded rather than healthy.
 *
 * Every probe is a typed Effect bounded by its own deadline: a wedged
 * dependency fails with {@link ReadinessCheckTimedOut} instead of holding the
 * probe open, and a driver error becomes {@link ReadinessCheckFailed}. The
 * caller only ever sees a stable pass/degraded/fail state; dependency detail
 * never reaches the probe body.
 */

export type ReadinessCheckState = "ok" | "degraded" | "skipped";

export type ReadinessCheckName = "database" | "storage" | "mailer";

/** A probe returned an error, or threw one. */
export class ReadinessCheckFailed extends Data.TaggedError("ReadinessCheckFailed")<{
  readonly check: ReadinessCheckName;
  readonly cause: unknown;
}> {}

/** A probe did not settle inside its deadline. */
export class ReadinessCheckTimedOut extends Data.TaggedError("ReadinessCheckTimedOut")<{
  readonly check: ReadinessCheckName;
  readonly timeoutMs: number;
}> {}

export type CheckFailure = ReadinessCheckFailed | ReadinessCheckTimedOut;

export type ReadinessBody = {
  readonly status: "ok" | "degraded" | "unavailable";
  readonly version: string;
  readonly deploymentId: string | null;
  readonly checks: {
    /** Kept as a literal for backward compatibility with existing probes. */
    readonly database: "ok" | "error";
    readonly latencyMs: number;
    readonly storage?: ReadinessCheckState | "error";
    readonly mailer?: ReadinessCheckState | "error";
  };
  readonly reason?: "timeout" | "check_failed";
};

export type ReadinessResult = {
  readonly httpStatus: 200 | 503;
  readonly body: ReadinessBody;
};

export type ReadinessOptions = {
  /** Runs the cheap dependency check; fails when the dependency is down. */
  readonly checkDatabase: () => Effect.Effect<void, unknown>;
  /**
   * Probes object storage. Return `skipped` only for a deployment that
   * intentionally has no object storage (none ship today); a missing binding
   * should fail.
   */
  readonly checkStorage?: () => Effect.Effect<ReadinessCheckState, unknown>;
  /** Probes the mail transport; `skipped` means email is intentionally off. */
  readonly checkMailer?: () => Effect.Effect<ReadinessCheckState, unknown>;
  readonly version: string;
  readonly deploymentId?: string | null;
  /** Per-check deadline. Defaults to 2s: enough for a warm hop, short enough to fail fast. */
  readonly timeoutMs?: number;
  readonly now?: () => number;
};

const DEFAULT_TIMEOUT_MS = 2_000;

type MutableChecks = {
  -readonly [Key in keyof ReadinessBody["checks"]]: ReadinessBody["checks"][Key];
};

type MutableBody = { -readonly [Key in keyof ReadinessBody]: ReadinessBody[Key] };

type CheckOutcome = {
  readonly status: ReadinessCheckState | "error";
  readonly timedOut: boolean;
};

/**
 * Run one probe with its own deadline and map everything to a stable outcome.
 * Interruption is preserved: a cancelled request must not be reported as a
 * dependency failure.
 */
const runCheck = (
  check: ReadinessCheckName,
  probe: (() => Effect.Effect<ReadinessCheckState, unknown>) | undefined,
  timeoutMs: number,
): Effect.Effect<CheckOutcome | undefined> => {
  if (!probe) return Effect.succeed(undefined);

  // `suspend` defers the factory call, so a synchronous throw (for example
  // while building a database layer) becomes a failed probe rather than an
  // escaped defect that turns `/api/ready` into a 500.
  return Effect.suspend(probe).pipe(
    Effect.mapError((cause) => new ReadinessCheckFailed({ check, cause })),
    Effect.timeoutOrElse({
      duration: timeoutMs,
      orElse: () => Effect.fail(new ReadinessCheckTimedOut({ check, timeoutMs })),
    }),
    Effect.map((status) => ({ status, timedOut: false })),
    Effect.catchTags({
      ReadinessCheckTimedOut: () => Effect.succeed({ status: "error" as const, timedOut: true }),
      ReadinessCheckFailed: () => Effect.succeed({ status: "error" as const, timedOut: false }),
    }),
    Effect.catchCauseIf(
      (cause) => !Cause.hasInterrupts(cause),
      () => Effect.succeed({ status: "error" as const, timedOut: false }),
    ),
  );
};

export const checkReadiness = ({
  checkDatabase,
  checkStorage,
  checkMailer,
  version,
  deploymentId,
  timeoutMs = DEFAULT_TIMEOUT_MS,
  now = Date.now,
}: ReadinessOptions): Effect.Effect<ReadinessResult> =>
  Effect.gen(function* () {
    const startedAt = now();

    // Every probe starts together, so the slowest dependency decides latency
    // instead of the sum of all deadlines.
    const [database, storage, mailer] = yield* Effect.all(
      [
        runCheck("database", () => checkDatabase().pipe(Effect.as("ok" as const)), timeoutMs),
        runCheck("storage", checkStorage, timeoutMs),
        runCheck("mailer", checkMailer, timeoutMs),
      ],
      { concurrency: 3 },
    );

    const outcomes = [database, storage, mailer].filter(
      (outcome): outcome is CheckOutcome => outcome !== undefined,
    );

    const unavailable = outcomes.some((outcome) => outcome.status === "error");

    const degraded = outcomes.some(
      (outcome) => outcome.status === "skipped" || outcome.status === "degraded",
    );

    const timedOut = outcomes.some((outcome) => outcome.timedOut);

    const checks: MutableChecks = {
      database: database?.status === "error" ? "error" : "ok",
      latencyMs: Math.max(0, Math.round(now() - startedAt)),
    };

    if (storage) checks.storage = storage.status;

    if (mailer) checks.mailer = mailer.status;

    const body: MutableBody = {
      status: unavailable ? "unavailable" : degraded ? "degraded" : "ok",
      version,
      deploymentId: deploymentId ?? null,
      checks,
    };

    if (unavailable) body.reason = timedOut ? "timeout" : "check_failed";

    return { httpStatus: unavailable ? 503 : 200, body };
  });
