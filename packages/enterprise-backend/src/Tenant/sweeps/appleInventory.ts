import { Effect } from "effect";
import type { HttpClient } from "effect/http";
import { Db } from "@mattrax/enterprise-core";
import { refreshAppleLocalAccounts, refreshAppleSecurityInfo } from "@mattrax/mdm-core";
import { refreshAppleApplicationInventory } from "../../Device/appleInventory.ts";
import { rotateAppleLocalAdminPasswords } from "@mattrax/mdm-apple";

export type AppleInventorySweepOptions = {
  /** Injectable clock for tests. Defaults to `new Date()`. */
  readonly now?: Date;
  /**
   * Queue the daily Apple inventory refreshes. Defaults to true; disable it in
   * tests that assert on the command queue.
   */
  readonly applicationInventory?: boolean;
  /** Application secret used to seal rotated local admin passwords. */
  readonly authSecret?: string;
};

export type AppleInventorySweepResult = {
  /** Apple devices whose installed-application inventory was requested. */
  readonly applicationInventoryRefreshes: number;
  /**
   * Macs asked for a fresh `SecurityInfo` report (FileVault key escrow and
   * Activation Lock state).
   */
  readonly securityInfoRefreshes: number;
  /** Macs asked for a fresh `UserList` local-account inventory. */
  readonly localAccountRefreshes: number;
  /** Managed local administrator passwords queued for scheduled rotation. */
  readonly localAdminPasswordsRotated: number;
};

/**
 * Apple inventory and local-admin housekeeping.
 *
 * iOS and macOS only report their applications on request, so the daily sweep
 * queues one `InstalledApplicationList` per device whose inventory is missing
 * or older than a day. A Mac's personal recovery key is only written when
 * FileVault is enabled, which is normally after enrolment, so ask any Mac whose
 * key is missing or whose security report is stale for a new `SecurityInfo`,
 * rate-limited per device. macOS reports local accounts only on request, so
 * queue one `UserList` per stale Mac. The tenant policy decides the local
 * admin rotation interval, the sweep caps how many devices change per tenant
 * per run, and the new password only replaces the sealed secret once the Mac
 * acknowledges `SetAutoAdminPassword`.
 */
export const runAppleInventorySweep = (
  options: AppleInventorySweepOptions = {},
): Effect.Effect<AppleInventorySweepResult, unknown, Db | HttpClient.HttpClient> =>
  Effect.gen(function* () {
    const db = yield* Db;
    const now = options.now ?? new Date();
    const result = {
      applicationInventoryRefreshes: 0,
      securityInfoRefreshes: 0,
      localAccountRefreshes: 0,
      localAdminPasswordsRotated: 0,
    };

    if (options.applicationInventory === false) return result;

    result.applicationInventoryRefreshes = yield* refreshAppleApplicationInventory(db, { now });

    const securityInfo = yield* refreshAppleSecurityInfo(db, { now });
    result.securityInfoRefreshes = securityInfo.requested;

    const localAccounts = yield* refreshAppleLocalAccounts(db, { now });
    result.localAccountRefreshes = localAccounts.requested;

    if (options.authSecret) {
      const rotation = yield* rotateAppleLocalAdminPasswords(db, {
        now,
        authSecret: options.authSecret,
      });

      result.localAdminPasswordsRotated = rotation.queued;
    }

    return result;
  });
