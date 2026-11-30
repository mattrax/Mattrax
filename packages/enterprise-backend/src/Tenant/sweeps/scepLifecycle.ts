import { Effect } from "effect";
import { Db } from "@mattrax/enterprise-core";
import { purgeExpiredScepCaTrust, rotateDueScepCas } from "../../Scep/scepLifecycle.ts";

export type ScepLifecycleSweepOptions = {
  /** Injectable clock for tests. Defaults to `new Date()`. */
  readonly now?: Date;
  /**
   * Rotate tenant SCEP CAs that have entered their rotation window. Defaults
   * to true; requires `authSecret` to unseal and reseal the CA key.
   */
  readonly scepCaRotation?: boolean;
  /** Application secret used to unseal and reseal the CA key. */
  readonly authSecret?: string;
};

export type ScepLifecycleSweepResult = {
  /** Tenant SCEP CAs rotated because they entered the rotation window. */
  readonly scepCaRotated: number;
  /** Tenants whose automatic CA rotation failed; retried next run. */
  readonly scepCaRotationFailed: number;
  /** Retired CA anchors dropped after their trust window closed. */
  readonly purgedScepCaTrust: number;
};

/**
 * Tenant SCEP CA lifecycle.
 *
 * A CA inside its rotation window is replaced by a successor: the successor
 * signs new and renewed identities, and the previous CA stays a verification
 * anchor until it expires. No identity is revoked, so a fleet survives the
 * rotation without re-enrolling.
 */
export const runScepLifecycleSweep = (
  options: ScepLifecycleSweepOptions = {},
): Effect.Effect<ScepLifecycleSweepResult, unknown, Db> =>
  Effect.gen(function* () {
    const db = yield* Db;
    const now = options.now ?? new Date();
    const result = {
      scepCaRotated: 0,
      scepCaRotationFailed: 0,
      purgedScepCaTrust: 0,
    };

    if (options.scepCaRotation === false) return result;

    const rotation = yield* rotateDueScepCas(db, {
      now,
      authSecret: options.authSecret,
    }).pipe(
      Effect.catch((error) =>
        Effect.logError("SCEP CA rotation sweep failed", { error }).pipe(
          Effect.as({ checked: 0, rotated: 0, failed: 0 }),
        ),
      ),
    );

    result.scepCaRotated = rotation.rotated;
    result.scepCaRotationFailed = rotation.failed;
    result.purgedScepCaTrust = yield* purgeExpiredScepCaTrust(db, now).pipe(
      Effect.catch(() => Effect.succeed(0)),
    );

    return result;
  });
