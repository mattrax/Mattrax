import { describe, expect, it } from "vitest";
import { directoryLinkPatch, groupMembershipMode } from "./[groupId]";

describe("group directory membership", () => {
  it("switches manual membership to directory mode before a link loads", () => {
    expect(groupMembershipMode(true, "manual")).toBe("directory");
    expect(groupMembershipMode(false, "manual")).toBe("manual");
  });

  it("saves a newly chosen directory link and clears it when switching away", () => {
    expect(directoryLinkPatch(null, true, "dir-1")).toEqual({ directoryGroupId: "dir-1" });
    expect(directoryLinkPatch("dir-1", true, "dir-1")).toEqual({});
    expect(directoryLinkPatch("dir-1", false, null)).toEqual({ directoryGroupId: null });
  });
});
