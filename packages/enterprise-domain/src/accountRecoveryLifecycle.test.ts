import { describe, expect, it } from "vitest";
import {
  ACCOUNT_RECOVERY_TRANSITIONS,
  accountRecoveryCanBeApproved,
  accountRecoveryCanBeCancelled,
  accountRecoveryCanBeRedeemed,
  accountRecoveryCanConsumeProof,
  accountRecoveryCanMintCompletion,
  accountRecoveryCanTransition,
  accountRecoveryIsLive,
  accountRecoveryIsTerminal,
} from "./accountRecoveryLifecycle";

describe("account recovery transitions", () => {
  it("lets the proof stage complete immediately or wait for approval", () => {
    expect(accountRecoveryCanTransition("pending_proof", "pending_approval")).toBe(true);
    expect(accountRecoveryCanTransition("pending_proof", "ready")).toBe(true);
    expect(accountRecoveryCanTransition("pending_approval", "ready")).toBe(true);
  });

  it("only completes from ready", () => {
    expect(accountRecoveryCanTransition("ready", "completed")).toBe(true);
    expect(accountRecoveryCanTransition("pending_approval", "completed")).toBe(false);
    expect(accountRecoveryCanTransition("pending_proof", "completed")).toBe(false);
  });

  it("can cancel every live stage but not a finished one", () => {
    for (const status of ["pending_proof", "pending_approval", "ready"] as const)
      expect(accountRecoveryCanTransition(status, "cancelled")).toBe(true);

    for (const status of ["completed", "cancelled"] as const) {
      expect(accountRecoveryCanTransition(status, "cancelled")).toBe(false);
      expect(accountRecoveryIsTerminal(status)).toBe(true);
    }
  });

  it("keeps every declared status in the table", () => {
    expect(Object.keys(ACCOUNT_RECOVERY_TRANSITIONS).sort()).toEqual(
      ["pending_proof", "pending_approval", "ready", "completed", "cancelled"].sort(),
    );
  });
});

describe("account recovery stage guards", () => {
  it("consumes only an untouched proof", () => {
    expect(accountRecoveryCanConsumeProof("pending_proof")).toBe(true);
    for (const status of ["pending_approval", "ready", "completed", "cancelled"] as const)
      expect(accountRecoveryCanConsumeProof(status)).toBe(false);
  });

  it("accepts approval from either waiting stage", () => {
    expect(accountRecoveryCanBeApproved("pending_proof")).toBe(true);
    expect(accountRecoveryCanBeApproved("pending_approval")).toBe(true);
    expect(accountRecoveryCanBeApproved("ready")).toBe(false);
  });

  it("mints a completion link from either waiting stage", () => {
    expect(accountRecoveryCanMintCompletion("pending_proof")).toBe(true);
    expect(accountRecoveryCanMintCompletion("pending_approval")).toBe(true);
    expect(accountRecoveryCanMintCompletion("ready")).toBe(false);
  });

  it("lets the public cancel link close only the proof stage", () => {
    expect(accountRecoveryCanBeCancelled("pending_proof")).toBe(true);
    for (const status of ["pending_approval", "ready", "completed", "cancelled"] as const)
      expect(accountRecoveryCanBeCancelled(status)).toBe(false);
  });

  it("redeems and considers live only the expected stages", () => {
    expect(accountRecoveryCanBeRedeemed("ready")).toBe(true);
    for (const status of ["pending_proof", "pending_approval", "completed", "cancelled"] as const) {
      expect(accountRecoveryCanBeRedeemed(status)).toBe(false);
      expect(accountRecoveryIsLive(status)).toBe(status.startsWith("pending"));
    }
    expect(accountRecoveryIsLive("ready")).toBe(true);
  });
});
