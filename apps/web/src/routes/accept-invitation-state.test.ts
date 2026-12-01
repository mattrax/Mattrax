import { describe, expect, it } from "vitest";
import { deriveAcceptInvitationStage } from "./accept-invitation-state";
import type { AcceptInvitationStageInput } from "./accept-invitation-state";

const base: AcceptInvitationStageInput = {
  linkRead: true,
  hasToken: true,
  previewPending: false,
  previewFailed: false,
  previewState: "valid",
  sessionPending: false,
  signedIn: true,
  accountUnverified: false,
  joined: false,
  wrongAccount: false,
  accepting: false,
};

describe("deriveAcceptInvitationStage", () => {
  it("starts in loading until the link and preview settle", () => {
    expect(deriveAcceptInvitationStage({ ...base, linkRead: false })).toBe("loading");
    expect(deriveAcceptInvitationStage({ ...base, previewPending: true })).toBe("loading");
  });

  it("shows a missing link before asking the session", () => {
    expect(deriveAcceptInvitationStage({ ...base, hasToken: false, signedIn: false })).toBe(
      "missing",
    );
  });

  it("maps every closed preview to its terminal stage even when signed out", () => {
    for (const [previewState, stage] of [
      ["accepted", "accepted"],
      ["expired", "expired"],
      ["canceled", "canceled"],
      ["superseded", "superseded"],
      ["unknown", "unknown"],
    ] as const)
      expect(deriveAcceptInvitationStage({ ...base, previewState, signedIn: false })).toBe(stage);
  });

  it("gates a valid link on the account", () => {
    expect(deriveAcceptInvitationStage({ ...base, signedIn: false })).toBe("signed-out");
    expect(deriveAcceptInvitationStage({ ...base, signedIn: false, accountUnverified: true })).toBe(
      "signed-out",
    );
    expect(deriveAcceptInvitationStage({ ...base, accountUnverified: true })).toBe("unverified");
    expect(deriveAcceptInvitationStage({ ...base, wrongAccount: true })).toBe("wrong-account");
    expect(deriveAcceptInvitationStage({ ...base, accepting: true })).toBe("submitting");
  });

  it("prefers a successful join over a stale mask mismatch or submission state", () => {
    expect(
      deriveAcceptInvitationStage({
        ...base,
        joined: true,
        wrongAccount: true,
        accepting: true,
      }),
    ).toBe("joined");
  });
});
