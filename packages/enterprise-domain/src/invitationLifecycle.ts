import { Schema } from "effect";
import { canTransition, isTerminalState, transitionTargets } from "./stateMachine.js";
import type { TransitionTable } from "./stateMachine.js";

/**
 * Tenant invitation lifecycle.
 *
 * An invitation is a bearer link mailed to one address. Its row outlives the
 * link: a resent invitation revives the same row with a new digest, accepting
 * one invitation closes its pending siblings, and a re-invite supersedes every
 * live link for the address. The dashboard and the preview endpoint both need
 * to know what a link currently does, so the rules live here instead of being
 * repeated as ad-hoc status checks.
 */

export const INVITATION_STATUSES = [
  "pending",
  "accepted",
  "canceled",
  "expired",
  "superseded",
] as const;

export const InvitationStatus = Schema.Literals(INVITATION_STATUSES);

export type InvitationStatus = typeof InvitationStatus.Type;

/**
 * Allowed moves:
 *
 * - `pending -> pending` is a resend: new digest, new expiry, same row.
 * - `pending -> accepted | canceled | expired | superseded` closes the link.
 * - `expired | superseded -> pending` revives the row when it is resent.
 * - `expired -> canceled` lets an administrator tidy a dead invitation.
 *
 * `accepted` and `canceled` are final. Accepting an invitation is also what
 * supersedes its pending siblings, which is why `pending -> superseded` is not
 * only a re-invite action.
 */
export const INVITATION_TRANSITIONS = {
  pending: ["pending", "accepted", "canceled", "expired", "superseded"],
  accepted: [],
  canceled: [],
  expired: ["pending", "canceled"],
  superseded: ["pending"],
} as const satisfies TransitionTable<InvitationStatus>;

export const invitationCanTransition = (from: InvitationStatus, to: InvitationStatus): boolean =>
  canTransition(INVITATION_TRANSITIONS, from, to);

export const invitationIsTerminal = (status: InvitationStatus): boolean =>
  isTerminalState(INVITATION_TRANSITIONS, status);

export const invitationTransitionTargets = (
  status: InvitationStatus,
): readonly InvitationStatus[] => transitionTargets(INVITATION_TRANSITIONS, status);

/** Rows whose link has not been closed yet. */
export const INVITATION_LIVE_STATUSES: readonly InvitationStatus[] = ["pending"];

/** A link can be accepted only while the row is pending and inside its window. */
export const INVITATION_ACCEPTABLE_STATUSES: readonly InvitationStatus[] = ["pending"];

/** Administrators can cancel a live link, or tidy one that already expired. */
export const INVITATION_CANCELABLE_STATUSES: readonly InvitationStatus[] = ["pending", "expired"];

/** A resend revives a live, expired or superseded row. Accepted/canceled are final. */
export const INVITATION_RESENDABLE_STATUSES: readonly InvitationStatus[] = [
  "pending",
  "expired",
  "superseded",
];

/** Only a live row can be closed because a newer invitation replaced it. */
export const INVITATION_SUPERSEDABLE_STATUSES: readonly InvitationStatus[] = ["pending"];

/** Only a live row can time out. Re-running the sweep is a no-op. */
export const INVITATION_EXPIRABLE_STATUSES: readonly InvitationStatus[] = ["pending"];

const statusIsOneOf = (allowed: readonly InvitationStatus[], value: string): boolean =>
  (allowed as readonly string[]).includes(value);

export const invitationIsExpired = (
  invitation: { readonly status: string; readonly expiresAt: Date },
  now: Date,
): boolean => invitation.status === "pending" && invitation.expiresAt <= now;

export const invitationIsAcceptable = (
  invitation: { readonly status: string; readonly expiresAt: Date },
  now: Date,
): boolean =>
  statusIsOneOf(INVITATION_ACCEPTABLE_STATUSES, invitation.status) &&
  !invitationIsExpired(invitation, now);

export const invitationCanBeCanceled = (status: string): boolean =>
  statusIsOneOf(INVITATION_CANCELABLE_STATUSES, status);

export const invitationCanBeResent = (status: string): boolean =>
  statusIsOneOf(INVITATION_RESENDABLE_STATUSES, status);

/**
 * Why a token cannot be accepted, or `null` when the row is still actionable.
 * This deliberately separates `accepted` from the other closures: accepting an
 * invitation twice is an idempotent success for an existing member, whereas a
 * canceled or replaced link is a conflict.
 */
export type InvitationAcceptanceRefusal =
  | "accepted"
  | "canceled"
  | "superseded"
  | "expired"
  | "closed";

export const invitationAcceptanceRefusal = (
  invitation: { readonly status: string; readonly expiresAt: Date },
  now: Date,
): InvitationAcceptanceRefusal | null => {
  if (invitation.status === "accepted") return "accepted";
  if (invitation.status === "canceled") return "canceled";
  if (invitation.status === "superseded") return "superseded";
  if (invitation.status === "expired" || invitationIsExpired(invitation, now)) return "expired";

  return invitationIsAcceptable(invitation, now) ? null : "closed";
};

/** What a visitor sees after opening a link. Terminal rows keep their reason. */
export const INVITATION_PREVIEW_STATES = [
  "valid",
  "expired",
  "accepted",
  "canceled",
  "superseded",
  "unknown",
] as const;

export const InvitationPreviewState = Schema.Literals(INVITATION_PREVIEW_STATES);

export type InvitationPreviewState = typeof InvitationPreviewState.Type;

export const invitationPreviewState = (
  invitation: { readonly status: string; readonly expiresAt: Date } | null | undefined,
  now: Date,
): InvitationPreviewState => {
  if (!invitation) return "unknown";

  switch (invitation.status) {
    case "pending":
      return invitation.expiresAt <= now ? "expired" : "valid";
    case "accepted":
    case "canceled":
    case "expired":
    case "superseded":
      return invitation.status;
    default:
      return "unknown";
  }
};
