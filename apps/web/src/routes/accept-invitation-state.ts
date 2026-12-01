import type { InvitationPreviewState } from "@mattrax/enterprise-domain/client";

/**
 * The acceptance page is a small state machine driven by two independent
 * sources: the invitation token (preview) and the current session. The browser
 * used to decide the stage with an inline chain of signal checks, which made
 * the precedence implicit and impossible to test. This module states it once.
 *
 * Precedence is deliberate:
 *
 * 1. The link itself wins. A closed link (accepted, expired, canceled, replaced)
 *    is shown even when the visitor is signed out, because signing in cannot
 *    revive it.
 * 2. Only a valid link reaches the account gates.
 * 3. `joined` is checked before `wrong-account`: the accept call is authoritative
 *    and a mask mismatch observed earlier must not hide a successful join.
 * 4. `submitting` is last so the button cannot swap away from a blocking state.
 */
export type AcceptInvitationStage =
  | "loading"
  | "missing"
  | "error"
  | "unknown"
  | "expired"
  | "canceled"
  | "superseded"
  | "accepted"
  | "signed-out"
  | "unverified"
  | "wrong-account"
  | "ready"
  | "submitting"
  | "joined";

export type AcceptInvitationStageInput = {
  /** The token has been read from the URL and the preview request has started. */
  readonly linkRead: boolean;
  readonly hasToken: boolean;
  readonly previewPending: boolean;
  readonly previewFailed: boolean;
  readonly previewState: InvitationPreviewState | undefined;
  readonly sessionPending: boolean;
  readonly signedIn: boolean;
  readonly accountUnverified: boolean;
  readonly joined: boolean;
  readonly wrongAccount: boolean;
  readonly accepting: boolean;
};

const terminalPreviewStages: Readonly<
  Partial<Record<InvitationPreviewState, AcceptInvitationStage>>
> = {
  unknown: "unknown",
  expired: "expired",
  canceled: "canceled",
  superseded: "superseded",
  accepted: "accepted",
};

export const deriveAcceptInvitationStage = (
  input: AcceptInvitationStageInput,
): AcceptInvitationStage => {
  if (!input.linkRead) return "loading";
  if (!input.hasToken) return "missing";
  if (input.previewPending) return "loading";
  if (input.previewFailed) return "error";

  const closed = input.previewState ? terminalPreviewStages[input.previewState] : undefined;

  if (closed) return closed;

  if (input.sessionPending) return "loading";
  if (!input.signedIn) return "signed-out";
  if (input.accountUnverified) return "unverified";
  if (input.joined) return "joined";
  if (input.wrongAccount) return "wrong-account";
  if (input.accepting) return "submitting";

  return "ready";
};
