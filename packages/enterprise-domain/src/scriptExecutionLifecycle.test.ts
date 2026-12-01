import { describe, expect, it } from "vitest";
import {
  SCRIPT_ACTIVE_STATUSES,
  SCRIPT_EXECUTION_TRANSITIONS,
  scriptExecutionCanTransition,
  scriptExecutionIsTerminal,
} from "./scripts";

describe("script execution lifecycle", () => {
  it("moves queued -> sent -> running -> outcome", () => {
    expect(scriptExecutionCanTransition("queued", "sent")).toBe(true);
    expect(scriptExecutionCanTransition("sent", "running")).toBe(true);
    expect(scriptExecutionCanTransition("running", "succeeded")).toBe(true);
    expect(scriptExecutionCanTransition("running", "failed")).toBe(true);
  });

  it("can expire from any active stage", () => {
    for (const status of SCRIPT_ACTIVE_STATUSES)
      expect(scriptExecutionCanTransition(status, "expired")).toBe(true);
  });

  it("treats active statuses as non-terminal and outcomes as terminal", () => {
    for (const status of SCRIPT_ACTIVE_STATUSES)
      expect(scriptExecutionIsTerminal(status)).toBe(false);

    for (const status of ["succeeded", "failed", "expired", "cancelled"] as const)
      expect(scriptExecutionIsTerminal(status)).toBe(true);
  });

  it("does not revive a finished run", () => {
    for (const from of ["succeeded", "failed", "expired", "cancelled"] as const)
      for (const to of SCRIPT_ACTIVE_STATUSES)
        expect(scriptExecutionCanTransition(from, to)).toBe(false);
  });

  it("keeps every declared status in the table", () => {
    expect(Object.keys(SCRIPT_EXECUTION_TRANSITIONS).sort()).toEqual(
      ["queued", "sent", "running", "succeeded", "failed", "expired", "cancelled"].sort(),
    );
  });
});
