import { describe, expect, it } from "vitest";
import { deriveAcceptOwnershipStage } from "./accept-ownership-state";
import type { AcceptOwnershipStageInput } from "./accept-ownership-state";

const base: AcceptOwnershipStageInput = {
  linkRead: true,
  hasToken: true,
  previewPending: false,
  previewFailed: false,
  previewState: "valid",
  acceptedNow: false,
  sessionPending: false,
  signedIn: true,
  accountUnverified: false,
  wrongAccount: false,
  accepting: false,
};

describe("deriveAcceptOwnershipStage", () => {
  it("starts in loading until the link and preview settle", () => {
    expect(deriveAcceptOwnershipStage({ ...base, linkRead: false })).toBe("loading");
    expect(deriveAcceptOwnershipStage({ ...base, previewPending: true })).toBe("loading");
    expect(deriveAcceptOwnershipStage({ ...base, previewFailed: true })).toBe("error");
  });

  it("maps the stored and derived preview states", () => {
    for (const [previewState, stage] of [
      ["accepted", "accepted"],
      ["expired", "expired"],
      ["cancelled", "cancelled"],
      ["stale", "stale"],
      ["unknown", "unknown"],
    ] as const)
      expect(deriveAcceptOwnershipStage({ ...base, previewState, signedIn: false })).toBe(stage);
  });

  it("reports a success in this browser before a stale session refetch", () => {
    expect(deriveAcceptOwnershipStage({ ...base, acceptedNow: true, signedIn: false })).toBe(
      "accepted-now",
    );
  });

  it("gates a valid link on the account", () => {
    expect(deriveAcceptOwnershipStage({ ...base, signedIn: false })).toBe("signed-out");
    expect(deriveAcceptOwnershipStage({ ...base, accountUnverified: true })).toBe("unverified");
    expect(deriveAcceptOwnershipStage({ ...base, wrongAccount: true })).toBe("wrong-account");
    expect(deriveAcceptOwnershipStage({ ...base, accepting: true })).toBe("submitting");
    expect(deriveAcceptOwnershipStage(base)).toBe("ready");
  });
});
