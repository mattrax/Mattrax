import { describe, expect, it } from "vitest";
import {
  OWNERSHIP_TRANSFER_TRANSITIONS,
  ownershipTransferCanTransition,
  ownershipTransferIsExpired,
  ownershipTransferIsTerminal,
  ownershipTransferPreviewIsActionable,
  ownershipTransferPreviewState,
} from "./ownershipTransferLifecycle";

const now = new Date("2026-01-01T00:00:00Z");
const future = new Date(now.getTime() + 60_000);
const past = new Date(now.getTime() - 60_000);

describe("ownership transfer transitions", () => {
  it("only moves a pending row", () => {
    for (const to of ["accepted", "cancelled", "expired"] as const)
      expect(ownershipTransferCanTransition("pending", to)).toBe(true);

    for (const from of ["accepted", "cancelled", "expired"] as const)
      for (const to of ["pending", "accepted", "cancelled", "expired"] as const)
        expect(ownershipTransferCanTransition(from, to)).toBe(false);
  });

  it("treats every non-pending state as terminal", () => {
    expect(ownershipTransferIsTerminal("pending")).toBe(false);
    expect(ownershipTransferIsTerminal("accepted")).toBe(true);
    expect(ownershipTransferIsTerminal("cancelled")).toBe(true);
    expect(ownershipTransferIsTerminal("expired")).toBe(true);
  });

  it("keeps every declared status in the table", () => {
    expect(Object.keys(OWNERSHIP_TRANSFER_TRANSITIONS).sort()).toEqual(
      ["accepted", "cancelled", "expired", "pending"].sort(),
    );
  });
});

describe("ownership transfer previews", () => {
  it("expires only a pending row past its window", () => {
    expect(ownershipTransferIsExpired({ status: "pending", expiresAt: past }, now)).toBe(true);
    expect(ownershipTransferIsExpired({ status: "pending", expiresAt: future }, now)).toBe(false);
    expect(ownershipTransferIsExpired({ status: "accepted", expiresAt: past }, now)).toBe(false);
  });

  it("maps stored states and derives expiry", () => {
    expect(ownershipTransferPreviewState({ status: "pending", expiresAt: future }, now)).toBe(
      "valid",
    );
    expect(ownershipTransferPreviewState({ status: "pending", expiresAt: past }, now)).toBe(
      "expired",
    );
    expect(ownershipTransferPreviewState({ status: "accepted", expiresAt: future }, now)).toBe(
      "accepted",
    );
    expect(ownershipTransferPreviewState({ status: "cancelled", expiresAt: future }, now)).toBe(
      "cancelled",
    );
    expect(ownershipTransferPreviewState({ status: "expired", expiresAt: future }, now)).toBe(
      "expired",
    );
    expect(ownershipTransferPreviewState(undefined, now)).toBe("unknown");
    expect(ownershipTransferPreviewState({ status: "corrupt", expiresAt: future }, now)).toBe(
      "unknown",
    );
  });

  it("only exposes a valid link as actionable", () => {
    expect(ownershipTransferPreviewIsActionable("valid")).toBe(true);
    for (const state of ["expired", "accepted", "cancelled", "stale", "unknown"] as const)
      expect(ownershipTransferPreviewIsActionable(state)).toBe(false);
  });
});
