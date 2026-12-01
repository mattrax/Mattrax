import { Cause, Context, Effect, Layer } from "effect";
import { ManagementBackend } from "@mattrax/management-backend";
import type { AppleFailureReport } from "@mattrax/management-backend";

/**
 * Best-effort record of a rejected Apple check-in.
 *
 * The report is bounded and written by the backend, and any failure is logged
 * rather than changing the empty 400 Apple expects. Keeping this separate from
 * `AppleCheckin` lets a host wire failure attribution without the check-in
 * queue, and keeps it available when the failure happened before any check-in
 * operation ran.
 */
export class AppleFailureLog extends Context.Service<AppleFailureLog, AppleFailureLog.Service>()(
  "@mattrax/dm-apple/AppleFailureLog",
) {
  static readonly make = (backend: ManagementBackend.Service): AppleFailureLog.Service => {
    const recordFailure = (report: AppleFailureReport): Effect.Effect<void> =>
      backend.appleRecordFailure
        ? (backend.appleRecordFailure(report).pipe(
            Effect.catchCauseIf(
              (cause) => !Cause.hasInterrupts(cause),
              (cause) =>
                Effect.logWarning(`Failed to record the Apple check-in failure: ${String(cause)}`),
            ),
          ) as Effect.Effect<void>)
        : Effect.void;

    return AppleFailureLog.of({ recordFailure });
  };

  static readonly layer = Layer.effect(
    AppleFailureLog,
    Effect.gen(function* () {
      const backend = yield* ManagementBackend;

      return AppleFailureLog.make(backend);
    }),
  );
}

export declare namespace AppleFailureLog {
  export type Service = {
    readonly recordFailure: (report: AppleFailureReport) => Effect.Effect<void>;
  };
}
