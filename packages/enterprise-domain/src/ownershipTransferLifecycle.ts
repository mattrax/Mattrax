import { Schema } from "effect";
import { canTransition, isTerminalState } from "./stateMachine.js";
import type { TransitionTable } from "./stateMachine.js";

/**
 * Tenant ownership transfer lifecycle.
 *
 * A transfer hands built-in owner authority from one account to another. The
 * row is a single-use link that can also be ended by either party (or by any
 * owner) before it is accepted. `stale` is not a stored state: it is what a
 * pending link becomes when one side no longer holds the membership the
 * transfer assumed, and it is resolved by cancelling the row.
 */

export const OWNERSHIP_TRANSFER_STATUSES = ["pending", "accepted", "cancelled", "expired"] as const;

export const OwnershipTransferStatus = Schema.Literals(OWNERSHIP_TRANSFER_STATUSES);

export type OwnershipTransferStatus = typeof OwnershipTransferStatus.Type;

/**
 * A pending transfer can be accepted, cancelled by either party, or timed out.
 * Accepted, cancelled and expired rows are final: a fresh handover needs a new
 * request rather than reopening this one.
 */
export const OWNERSHIP_TRANSFER_TRANSITIONS = {
  pending: ["accepted", "cancelled", "expired"],
  accepted: [],
  cancelled: [],
  expired: [],
} as const satisfies TransitionTable<OwnershipTransferStatus>;

export const ownershipTransferCanTransition = (
  from: OwnershipTransferStatus,
  to: OwnershipTransferStatus,
): boolean => canTransition(OWNERSHIP_TRANSFER_TRANSITIONS, from, to);

export const ownershipTransferIsTerminal = (status: OwnershipTransferStatus): boolean =>
  isTerminalState(OWNERSHIP_TRANSFER_TRANSITIONS, status);

/** Rows that must close when a new request is made or the sweep runs. */
export const OWNERSHIP_TRANSFER_PENDING_STATUSES: readonly OwnershipTransferStatus[] = ["pending"];

export const ownershipTransferIsExpired = (
  transfer: { readonly status: string; readonly expiresAt: Date },
  now: Date,
): boolean => transfer.status === "pending" && transfer.expiresAt <= now;

/**
 * Preview states add `stale` (pending, but a membership precondition is gone)
 * and `unknown` (no row for the token). Neither is stored in the status column.
 */
export const OWNERSHIP_TRANSFER_PREVIEW_STATES = [
  "valid",
  "expired",
  "accepted",
  "cancelled",
  "stale",
  "unknown",
] as const;

export const OwnershipTransferPreviewState = Schema.Literals(OWNERSHIP_TRANSFER_PREVIEW_STATES);

export type OwnershipTransferPreviewState = typeof OwnershipTransferPreviewState.Type;

export const ownershipTransferPreviewState = (
  transfer: { readonly status: string; readonly expiresAt: Date } | null | undefined,
  now: Date,
): OwnershipTransferPreviewState => {
  if (!transfer) return "unknown";

  switch (transfer.status) {
    case "pending":
      return transfer.expiresAt <= now ? "expired" : "valid";
    case "accepted":
    case "cancelled":
    case "expired":
      return transfer.status;
    default:
      return "unknown";
  }
};

/** A link is actionable only while its preview is `valid`. */
export const ownershipTransferPreviewIsActionable = (
  state: OwnershipTransferPreviewState,
): boolean => state === "valid";
