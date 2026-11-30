import { Effect } from "effect";
import { Db, schema as s } from "@mattrax/enterprise-core";
import {
  syncDirectoryGroupsForTenant,
  syncDynamicGroupsForTenant,
} from "@mattrax/mdm-core";

export type GroupMembershipSweepOptions = {
  /** Injectable clock for tests. Defaults to `new Date()`. */
  readonly now?: Date;
  /** Recompute dynamic group membership. Defaults to true. */
  readonly dynamicGroups?: boolean;
  /**
   * Recompute device groups linked to a directory group. Defaults to true; the
   * daily run is the backstop for a missed SCIM/Entra/device-link event.
   */
  readonly directoryGroups?: boolean;
};

export type GroupMembershipSweepResult = {
  /** Dynamic groups whose materialised membership was recomputed. */
  readonly dynamicGroupsEvaluated: number;
  /** Directory-linked device groups whose derived membership was recomputed. */
  readonly directoryGroupsEvaluated: number;
};

/**
 * Recompute group membership for every tenant.
 *
 * Dynamic rules can depend on last-seen age and inventory health, so daily
 * maintenance is the backstop even when a device never checks in again.
 * Directory-linked groups are recomputed for the same reason: a dropped
 * SCIM/Entra notification or device-user edit must not leave a leaver's devices
 * in a group forever. Both are tenant-scoped: one pass per tenant.
 */
export const runGroupMembershipSweep = (
  options: GroupMembershipSweepOptions = {},
): Effect.Effect<GroupMembershipSweepResult, unknown, Db> =>
  Effect.gen(function* () {
    const db = yield* Db;
    const now = options.now ?? new Date();
    const result = {
      dynamicGroupsEvaluated: 0,
      directoryGroupsEvaluated: 0,
    };

    const organizations = yield* db.select({ id: s.organization.id }).from(s.organization);

    for (const organization of organizations) {
      if (options.dynamicGroups !== false) {
        const evaluated = yield* syncDynamicGroupsForTenant(db, organization.id, { now });
        result.dynamicGroupsEvaluated += evaluated.length;
      }

      if (options.directoryGroups !== false) {
        const evaluated = yield* syncDirectoryGroupsForTenant(db, organization.id, { now });
        result.directoryGroupsEvaluated += evaluated.length;
      }
    }

    return result;
  });
