import type { OwnershipTransferPreviewState } from "@mattrax/enterprise-domain/client";

/**
 * The ownership acceptance page shares the invitation page's shape but has one
 * extra success stage: once this browser has accepted the transfer, `accepted-now`
 * replaces the `accepted` preview stage so the target sees that they own the
 * tenant rather than "already accepted".
 *
 * Precedence is deliberate:
 *
 * 1. The link's own state wins over the session, so a closed link never looks
 *    actionable to a signed-out visitor.
 * 2. `accepted-now` is checked before the session gates because the accept call
 *    already proved the account; a stale session refetch must not flash the
 *    signed-out screen after success.
 * 3. `submitting` is last so a blocking state cannot be covered by a spinner.
 */
export type AcceptOwnershipStage =
  | "loading"
  | "missing"
  | "error"
  | "unknown"
  | "expired"
  | "accepted"
  | "cancelled"
  | "stale"
  | "signed-out"
  | "unverified"
  | "wrong-account"
  | "ready"
  | "submitting"
  | "accepted-now";

export type AcceptOwnershipStageInput = {
  readonly linkRead: boolean;
  readonly hasToken: boolean;
  readonly previewPending: boolean;
  readonly previewFailed: boolean;
  readonly previewState: OwnershipTransferPreviewState | undefined;
  /** The accept response has landed in this browser. */
  readonly acceptedNow: boolean;
  readonly sessionPending: boolean;
  readonly signedIn: boolean;
  readonly accountUnverified: boolean;
  readonly wrongAccount: boolean;
  readonly accepting: boolean;
};

const terminalPreviewStages: Readonly<
  Partial<Record<OwnershipTransferPreviewState, AcceptOwnershipStage>>
> = {
  unknown: "unknown",
  expired: "expired",
  accepted: "accepted",
  cancelled: "cancelled",
  stale: "stale",
};

export const deriveAcceptOwnershipStage = (
  input: AcceptOwnershipStageInput,
): AcceptOwnershipStage => {
  if (!input.linkRead) return "loading";
  if (!input.hasToken) return "missing";
  if (input.previewPending) return "loading";
  if (input.previewFailed) return "error";

  const closed = input.previewState ? terminalPreviewStages[input.previewState] : undefined;

  if (closed) return closed;
  if (input.acceptedNow) return "accepted-now";
  if (input.sessionPending) return "loading";
  if (!input.signedIn) return "signed-out";
  if (input.accountUnverified) return "unverified";
  if (input.wrongAccount) return "wrong-account";
  if (input.accepting) return "submitting";

  return "ready";
};
