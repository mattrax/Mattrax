import { describe, expect, it } from "vitest";
import {
  INVITATION_TRANSITIONS,
  invitationAcceptanceRefusal,
  invitationCanBeCanceled,
  invitationCanBeResent,
  invitationCanTransition,
  invitationIsAcceptable,
  invitationIsExpired,
  invitationIsTerminal,
  invitationPreviewState,
} from "./invitationLifecycle";

const now = new Date("2026-01-01T00:00:00Z");
const future = new Date(now.getTime() + 60_000);
const past = new Date(now.getTime() - 60_000);

describe("invitation transitions", () => {
  it("closes a live invitation in every supported way", () => {
    for (const to of ["accepted", "canceled", "expired", "superseded"] as const)
      expect(invitationCanTransition("pending", to)).toBe(true);
  });

  it("revives only expired and superseded rows on resend", () => {
    expect(invitationCanTransition("expired", "pending")).toBe(true);
    expect(invitationCanTransition("superseded", "pending")).toBe(true);
    expect(invitationCanTransition("accepted", "pending")).toBe(false);
    expect(invitationCanTransition("canceled", "pending")).toBe(false);
  });

  it("treats accepted and canceled as terminal", () => {
    expect(invitationIsTerminal("accepted")).toBe(true);
    expect(invitationIsTerminal("canceled")).toBe(true);
    expect(invitationIsTerminal("expired")).toBe(false);
  });

  it("keeps every declared status in the table", () => {
    expect(Object.keys(INVITATION_TRANSITIONS).sort()).toEqual(
      ["accepted", "canceled", "expired", "pending", "superseded"].sort(),
    );
  });
});

describe("invitation predicates", () => {
  it("only accepts a pending row inside its window", () => {
    expect(invitationIsExpired({ status: "pending", expiresAt: past }, now)).toBe(true);
    expect(invitationIsExpired({ status: "accepted", expiresAt: past }, now)).toBe(false);
    expect(invitationIsAcceptable({ status: "pending", expiresAt: future }, now)).toBe(true);
    expect(invitationIsAcceptable({ status: "pending", expiresAt: past }, now)).toBe(false);
    expect(invitationIsAcceptable({ status: "expired", expiresAt: future }, now)).toBe(false);
  });

  it("derives cancellation and resend from the transition table", () => {
    expect(invitationCanBeCanceled("pending")).toBe(true);
    expect(invitationCanBeCanceled("expired")).toBe(true);
    expect(invitationCanBeCanceled("accepted")).toBe(false);
    expect(invitationCanBeResent("superseded")).toBe(true);
    expect(invitationCanBeResent("canceled")).toBe(false);
  });
});

describe("invitationAcceptanceRefusal", () => {
  it("allows only a live pending row", () => {
    expect(invitationAcceptanceRefusal({ status: "pending", expiresAt: future }, now)).toBeNull();
  });

  it("names each closed state", () => {
    expect(invitationAcceptanceRefusal({ status: "pending", expiresAt: past }, now)).toBe(
      "expired",
    );
    expect(invitationAcceptanceRefusal({ status: "expired", expiresAt: future }, now)).toBe(
      "expired",
    );
    expect(invitationAcceptanceRefusal({ status: "accepted", expiresAt: future }, now)).toBe(
      "accepted",
    );
    expect(invitationAcceptanceRefusal({ status: "canceled", expiresAt: future }, now)).toBe(
      "canceled",
    );
    expect(invitationAcceptanceRefusal({ status: "superseded", expiresAt: future }, now)).toBe(
      "superseded",
    );
    expect(invitationAcceptanceRefusal({ status: "corrupt", expiresAt: future }, now)).toBe(
      "closed",
    );
  });
});

describe("invitationPreviewState", () => {
  it("turns a live row into valid or expired", () => {
    expect(invitationPreviewState({ status: "pending", expiresAt: future }, now)).toBe("valid");
    expect(invitationPreviewState({ status: "pending", expiresAt: past }, now)).toBe("expired");
  });

  it("keeps the reason a link closed", () => {
    for (const status of ["accepted", "canceled", "expired", "superseded"] as const)
      expect(invitationPreviewState({ status, expiresAt: future }, now)).toBe(status);
  });

  it("reports a missing token and an unreadable status as unknown", () => {
    expect(invitationPreviewState(undefined, now)).toBe("unknown");
    expect(invitationPreviewState({ status: "corrupt", expiresAt: future }, now)).toBe("unknown");
  });
});
