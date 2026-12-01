import { describe, expect, it } from "vitest";
import {
  DEVICE_COMMAND_ACTIVE_STATUSES,
  DEVICE_COMMAND_TRANSITIONS,
  DEVICE_LIFECYCLE_TRANSITIONS,
  deviceCanTransition,
  deviceCommandCanTransition,
  deviceCommandIsActive,
  deviceCommandIsTerminal,
} from "./Device";

describe("device enrolment lifecycle", () => {
  it("moves unenrolled -> enrolling -> enrolled", () => {
    expect(deviceCanTransition("unenrolled", "enrolling")).toBe(true);
    expect(deviceCanTransition("enrolling", "enrolled")).toBe(true);
  });

  it("lets a managed device start and cancel an unenrol", () => {
    expect(deviceCanTransition("enrolled", "unenrolling")).toBe(true);
    expect(deviceCanTransition("unenrolling", "enrolled")).toBe(true);
    expect(deviceCanTransition("unenrolling", "unenrolled")).toBe(true);
  });

  it("can close enrolment directly, but never starts unenrolling first", () => {
    expect(deviceCanTransition("enrolling", "unenrolled")).toBe(true);
    expect(deviceCanTransition("enrolled", "unenrolled")).toBe(true);
    expect(deviceCanTransition("unenrolled", "unenrolling")).toBe(false);
  });

  it("keeps every declared status in the table", () => {
    expect(Object.keys(DEVICE_LIFECYCLE_TRANSITIONS).sort()).toEqual(
      ["enrolling", "enrolled", "unenrolling", "unenrolled"].sort(),
    );
  });
});

describe("device command lifecycle", () => {
  it("treats outcomes, not active delivery stages, as terminal", () => {
    for (const status of DEVICE_COMMAND_ACTIVE_STATUSES)
      expect(deviceCommandIsTerminal(status)).toBe(false);

    for (const status of ["succeeded", "failed", "expired", "superseded", "cancelled"] as const)
      expect(deviceCommandIsTerminal(status)).toBe(true);
  });

  it("allows delivery retries inside the active states", () => {
    expect(deviceCommandCanTransition("sent", "queued")).toBe(true);
    expect(deviceCommandCanTransition("deferred", "sent")).toBe(true);
    expect(deviceCommandCanTransition("queued", "accepted")).toBe(true);
  });

  it("does not revive a terminal command", () => {
    for (const from of ["succeeded", "failed", "expired", "superseded", "cancelled"] as const)
      for (const to of DEVICE_COMMAND_ACTIVE_STATUSES)
        expect(deviceCommandCanTransition(from, to)).toBe(false);
  });

  it("normalises legacy and unreadable values before deciding activity", () => {
    expect(deviceCommandIsActive("not-now")).toBe(true);
    expect(deviceCommandIsActive("deferred")).toBe(true);
    expect(deviceCommandIsActive("unknown")).toBe(false);
    expect(deviceCommandIsActive(undefined)).toBe(false);
  });

  it("keeps every declared status in the table", () => {
    expect(Object.keys(DEVICE_COMMAND_TRANSITIONS).sort()).toEqual(
      [
        "queued",
        "sent",
        "accepted",
        "deferred",
        "succeeded",
        "failed",
        "expired",
        "superseded",
        "cancelled",
        "unknown",
      ].sort(),
    );
  });
});
