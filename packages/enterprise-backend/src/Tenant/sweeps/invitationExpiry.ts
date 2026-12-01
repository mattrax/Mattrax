import { and, inArray, lt } from "drizzle-orm";
import { Effect } from "effect";
import { Db } from "@mattrax/enterprise-core";
import { INVITATION_EXPIRABLE_STATUSES } from "@mattrax/enterprise-domain";
import { schema as s } from "../../schema.ts";

export type InvitationExpirySweepOptions = {
  /** Injectable clock for tests. Defaults to `new Date()`. */
  readonly now?: Date;
};

export type InvitationExpirySweepResult = {
  readonly expiredInvitations: number;
};

/**
 * Expire pending invitations whose acceptance window has closed.
 *
 * Safe to run repeatedly: only `pending` rows move to `expired`.
 */
export const runInvitationExpirySweep = (
  options: InvitationExpirySweepOptions = {},
): Effect.Effect<InvitationExpirySweepResult, unknown, Db> =>
  Effect.gen(function* () {
    const db = yield* Db;
    const now = options.now ?? new Date();
    const result = { expiredInvitations: 0 };

    const expiredInvitations = yield* db
      .select({ id: s.invitation.id })
      .from(s.invitation)
      .where(
        and(
          inArray(s.invitation.status, [...INVITATION_EXPIRABLE_STATUSES]),
          lt(s.invitation.expiresAt, now),
        ),
      );

    if (expiredInvitations.length > 0) {
      yield* db
        .update(s.invitation)
        .set({ status: "expired", updatedAt: now })
        .where(
          inArray(
            s.invitation.id,
            expiredInvitations.map((row) => row.id),
          ),
        );

      result.expiredInvitations = expiredInvitations.length;
    }

    return result;
  });
