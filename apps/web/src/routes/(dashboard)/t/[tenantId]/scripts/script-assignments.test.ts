import { describe, expect, it } from "vitest";
import { shouldSeedScriptAssignments } from "./[scriptId]";

describe("script assignment seeding", () => {
  it("reseeds when the route moves to another script even with unsaved edits", () => {
    expect(shouldSeedScriptAssignments("script-a", "script-b", true)).toBe(true);
    expect(shouldSeedScriptAssignments(undefined, "script-a", true)).toBe(true);
  });

  it("keeps unsaved edits across a refetch of the same script", () => {
    expect(shouldSeedScriptAssignments("script-a", "script-a", true)).toBe(false);
    expect(shouldSeedScriptAssignments("script-a", "script-a", false)).toBe(true);
  });
});
