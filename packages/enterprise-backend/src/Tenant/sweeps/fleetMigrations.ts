import { Effect } from "effect";
import { Db } from "@mattrax/enterprise-core";
import { sweepFleetMigrations } from "../../Device/fleetMigration.ts";

export type FleetMigrationSweepOptions = {
  /** Injectable clock for tests. Defaults to `new Date()`. */
  readonly now?: Date;
  /**
   * Reconcile fleet migration cohorts: a device that reappeared is marked
   * enrolled and one past its window becomes stuck. Defaults to true; the
   * dashboard runs the same reconciliation when a cohort is opened.
   */
  readonly fleetMigrations?: boolean;
};

export type FleetMigrationSweepResult = {
  /** Migration devices whose return was detected during this run. */
  readonly migrationDevicesEnrolled: number;
  /** Migration devices declared stuck because their window closed. */
  readonly migrationDevicesStuck: number;
};

/**
 * Fleet migration cohort reconciliation. A device that reappears after its
 * unenrol is matched by serial, and one that has not returned inside its cohort
 * window becomes stuck. The dashboard reconciles on read too; this is the
 * backstop for a cohort nobody opens.
 */
export const runFleetMigrationSweep = (
  options: FleetMigrationSweepOptions = {},
): Effect.Effect<FleetMigrationSweepResult, unknown, Db> =>
  Effect.gen(function* () {
    const db = yield* Db;
    const now = options.now ?? new Date();
    const result = {
      migrationDevicesEnrolled: 0,
      migrationDevicesStuck: 0,
    };

    if (options.fleetMigrations === false) return result;

    const migrations = yield* sweepFleetMigrations(db, { now });

    result.migrationDevicesEnrolled = migrations.enrolled;
    result.migrationDevicesStuck = migrations.stuck;

    return result;
  });
