import { describe, expect, it } from "vitest";
import { directoryLinkPatch, groupMembershipMode, preferredDirectoryGroupId } from "./[groupId]";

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

  it("auto-selects the saved link before the first page and never invents one", () => {
    expect(preferredDirectoryGroupId(null, "saved", "first")).toBe("saved");
    expect(preferredDirectoryGroupId("chosen", "saved", "first")).toBe("chosen");
    expect(preferredDirectoryGroupId(null, null, "first")).toBe("first");
    expect(preferredDirectoryGroupId(null, null, undefined)).toBeNull();
  });
});
