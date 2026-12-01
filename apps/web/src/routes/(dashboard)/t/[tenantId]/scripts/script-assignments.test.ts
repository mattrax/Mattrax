import { DeviceId, GroupId } from "@mattrax/crypto";
import { describe, expect, it } from "vitest";
import { seedScriptAssignments, shouldSeedScriptAssignments } from "./[scriptId]";

describe("script assignment seeding", () => {
  it("reseeds when the route moves to another script even with unsaved edits", () => {
    expect(shouldSeedScriptAssignments("script-a", "script-b", true)).toBe(true);
    expect(shouldSeedScriptAssignments(undefined, "script-a", true)).toBe(true);
  });

  it("keeps unsaved edits across a refetch of the same script", () => {
    expect(shouldSeedScriptAssignments("script-a", "script-a", true)).toBe(false);
    expect(shouldSeedScriptAssignments("script-a", "script-a", false)).toBe(true);
  });

  it("advances seededScriptId and clears dirty when script A becomes script B", () => {
    const state = {
      seededScriptId: "script-a",
      dirty: true,
      groupIds: new Set(["group-a"]),
      deviceIds: new Set(["device-a"]),
    };
    const next = seedScriptAssignments(state, "script-b", {
      groups: [{ id: GroupId.fromParam("group-b"), name: "B" }],
      devices: [{ id: DeviceId.fromParam("device-b"), name: "B" }],
    });

    expect(next).not.toBe(state);
    expect(next.seededScriptId).toBe("script-b");
    expect(next.dirty).toBe(false);
    expect([...next.groupIds]).toEqual(["group-b"]);
    expect([...next.deviceIds]).toEqual(["device-b"]);
    // The old script's state object is untouched.
    expect([...state.groupIds]).toEqual(["group-a"]);
  });

  it("returns the same state across a dirty refetch of the current script", () => {
    const state = {
      seededScriptId: "script-b",
      dirty: true,
      groupIds: new Set(["group-b"]),
      deviceIds: new Set(["device-b"]),
    };

    expect(
      seedScriptAssignments(state, "script-b", {
        groups: [{ id: GroupId.fromParam("other"), name: "Other" }],
        devices: [],
      }),
    ).toBe(state);
  });
});
