import { Schema } from "effect";
import { canTransition, isTerminalState } from "./stateMachine.js";
import type { TransitionTable } from "./stateMachine.js";

/**
 * Break-glass account recovery lifecycle.
 *
 * The ceremony has two independent gates (proof of the verified address and,
 * for shared accounts, another owner's approval) and two single-use links
 * (proof and completion). Approval and proof can arrive in either order, so
 * the stored status alone never carries every guard; it does, however, describe
 * which link is currently live. The rules below keep that set explicit.
 */

export const ACCOUNT_RECOVERY_STATUSES = [
  /** The proof link has not been used yet. */
  "pending_proof",
  /** Email control is proven; another owner must approve. */
  "pending_approval",
  /** A single-use completion link exists and can sign the account in. */
  "ready",
  "completed",
  "cancelled",
] as const;

export const AccountRecoveryLifecycleStatus = Schema.Literals(ACCOUNT_RECOVERY_STATUSES);

export type AccountRecoveryLifecycleStatus = typeof AccountRecoveryLifecycleStatus.Type;

/**
 * - Consuming the proof link moves `pending_proof` to `pending_approval` or,
 *   when no approval is required (or one already arrived), straight to `ready`.
 * - Approving can mint the completion link from either waiting state.
 * - Redeeming the completion link completes the ceremony.
 * - Cancelling closes any live state; the public cancel action only ever sees
 *   `pending_proof`, but an operator or a replacement request may close more.
 */
export const ACCOUNT_RECOVERY_TRANSITIONS = {
  pending_proof: ["pending_approval", "ready", "cancelled"],
  pending_approval: ["ready", "cancelled"],
  ready: ["completed", "cancelled"],
  completed: [],
  cancelled: [],
} as const satisfies TransitionTable<AccountRecoveryLifecycleStatus>;

export const accountRecoveryCanTransition = (
  from: AccountRecoveryLifecycleStatus,
  to: AccountRecoveryLifecycleStatus,
): boolean => canTransition(ACCOUNT_RECOVERY_TRANSITIONS, from, to);

export const accountRecoveryIsTerminal = (status: AccountRecoveryLifecycleStatus): boolean =>
  isTerminalState(ACCOUNT_RECOVERY_TRANSITIONS, status);

/** Ceremonies that have not completed or been cancelled. */
export const ACCOUNT_RECOVERY_LIVE_STATUSES: readonly AccountRecoveryLifecycleStatus[] = [
  "pending_proof",
  "pending_approval",
  "ready",
];

/** Only the untouched proof link can be consumed, and only once. */
export const ACCOUNT_RECOVERY_PROOF_STATUSES: readonly AccountRecoveryLifecycleStatus[] = [
  "pending_proof",
];

/** States from which an owner's approval is accepted. */
export const ACCOUNT_RECOVERY_APPROVABLE_STATUSES: readonly AccountRecoveryLifecycleStatus[] = [
  "pending_proof",
  "pending_approval",
];

/** States from which the completion link can be minted. */
export const ACCOUNT_RECOVERY_MINTABLE_STATUSES: readonly AccountRecoveryLifecycleStatus[] = [
  "pending_proof",
  "pending_approval",
];

/** The public cancel link is minted with the proof link, so it only closes that stage. */
export const ACCOUNT_RECOVERY_CANCELLABLE_STATUSES: readonly AccountRecoveryLifecycleStatus[] = [
  "pending_proof",
];

/** Only a `ready` ceremony can be exchanged for a session. */
export const ACCOUNT_RECOVERY_REDEEMABLE_STATUSES: readonly AccountRecoveryLifecycleStatus[] = [
  "ready",
];

const statusIsOneOf = (
  allowed: readonly AccountRecoveryLifecycleStatus[],
  value: string,
): boolean => (allowed as readonly string[]).includes(value);

export const accountRecoveryIsLive = (status: string): boolean =>
  statusIsOneOf(ACCOUNT_RECOVERY_LIVE_STATUSES, status);

export const accountRecoveryCanConsumeProof = (status: string): boolean =>
  statusIsOneOf(ACCOUNT_RECOVERY_PROOF_STATUSES, status);

export const accountRecoveryCanBeApproved = (status: string): boolean =>
  statusIsOneOf(ACCOUNT_RECOVERY_APPROVABLE_STATUSES, status);

export const accountRecoveryCanMintCompletion = (status: string): boolean =>
  statusIsOneOf(ACCOUNT_RECOVERY_MINTABLE_STATUSES, status);

export const accountRecoveryCanBeCancelled = (status: string): boolean =>
  statusIsOneOf(ACCOUNT_RECOVERY_CANCELLABLE_STATUSES, status);

export const accountRecoveryCanBeRedeemed = (status: string): boolean =>
  statusIsOneOf(ACCOUNT_RECOVERY_REDEEMABLE_STATUSES, status);
