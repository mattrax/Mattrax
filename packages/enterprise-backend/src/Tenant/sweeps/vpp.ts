import { Effect } from "effect";
import type { HttpClient } from "effect/http";
import { Db } from "@mattrax/enterprise-core";
import { SYSTEM_AUDIT_ACTIONS, writeSystemAudit } from "@mattrax/mdm-core";
import { makeVppStore } from "../../Apple/vppStore.ts";

/** Lazy Apps and Books client, injectable so a failed chunk can be exercised. */
export type VppClientLoader = () => Promise<typeof import("@mattrax/apple-business-manager")>;

export type VppSyncSweepOptions = {
  /** Injectable clock for tests. Defaults to `new Date()`. */
  readonly now?: Date;
  /** Refresh due Apps and Books assets. Defaults to true. */
  readonly vppSync?: boolean;
  /**
   * Application secret used to decrypt Apps and Books content tokens for the
   * scheduled licence sync. Without it the sync is skipped (manual sync still
   * works through the API).
   */
  readonly authSecret?: string;
  /** Lazy Apps and Books client loader; defaults to the module import. */
  readonly vppClientLoader?: VppClientLoader;
};

export type VppSyncSweepResult = {
  /** Apps and Books licence pools refreshed by the scheduled sync. */
  readonly vppSynced: number;
  /** Tenants whose Apps and Books sync failed this run. */
  readonly vppFailed: number;
};

/**
 * Stable log message for a scheduled Apps and Books client that could not be
 * loaded. The sweep is skipped for the run; the next daily tick retries.
 */
export const VPP_CLIENT_LOAD_FAILED =
  "Scheduled Apps and Books sync skipped: the client could not be loaded";

/** One-line, secret-free description of a boundary failure cause. */
const describeFailure = (cause: unknown): string =>
  cause instanceof Error ? `${cause.name}: ${cause.message}` : String(cause);

/**
 * Apps and Books licence pools. Apple's counts change when licences are
 * purchased, returned or revoked elsewhere, and the manual sync button is easy
 * to forget. Tenants are refreshed at most once a day; a failed sync is
 * recorded on the token row and retried by the next run.
 */
export const runVppSyncSweep = (
  options: VppSyncSweepOptions = {},
): Effect.Effect<VppSyncSweepResult, unknown, Db | HttpClient.HttpClient> =>
  Effect.gen(function* () {
    const db = yield* Db;
    const now = options.now ?? new Date();
    const result = { vppSynced: 0, vppFailed: 0 };

    if (options.vppSync === false || !options.authSecret) return result;

    // Apps and Books sync is a daily cron path; the VPP client is imported
    // here so it stays out of the API Worker's startup closure. A chunk that
    // cannot be loaded is logged and skips this step: it must not fail the
    // rest of maintenance (or become a defect `Effect.catch` cannot see).
    const loadVppClient =
      options.vppClientLoader ?? (() => import("@mattrax/apple-business-manager"));
    const vppClient = yield* Effect.tryPromise({
      try: () => loadVppClient(),
      catch: (cause) => cause,
    }).pipe(
      Effect.catch((error) =>
        Effect.logWarning(VPP_CLIENT_LOAD_FAILED, { cause: describeFailure(error) }).pipe(
          Effect.as(undefined),
        ),
      ),
    );

    if (vppClient) {
      const vpp = yield* vppClient.syncScheduledVppAssets({
        store: makeVppStore(db),
        authSecret: options.authSecret,
        now,
      });

      result.vppSynced = vpp.synced;
      result.vppFailed = vpp.failed;

      // The service owns the Apple call and counters; the host writes the
      // audit row because only it has the tenant audit store. Each released
      // seat is recorded once, with the reason the sweep reclaimed it.
      for (const seat of vpp.releasedUserSeats)
        yield* writeSystemAudit(db, {
          organizationId: seat.organizationId,
          action: SYSTEM_AUDIT_ACTIONS.vppUserLicenceReleased,
          targetType: "directoryUser",
          targetId: seat.userId,
          metadata: {
            adamId: seat.adamId,
            clientUserId: seat.clientUserId,
            reason: seat.reason,
          },
        }).pipe(
          Effect.catch((error) =>
            Effect.logWarning("Apps and Books seat release audit failed", {
              organizationId: seat.organizationId,
              userId: seat.userId,
              cause: describeFailure(error),
            }),
          ),
        );
    }

    return result;
  });
