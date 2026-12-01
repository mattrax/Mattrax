import { describe, expect, it } from "vitest";
import { applicationAssignmentDiff } from "~/lib/enterprise/application-save";

describe("applicationAssignmentDiff", () => {
  it("includes an off-page assignment and an on-page removal", () => {
    const patch = applicationAssignmentDiff(
      { groups: [], userGroups: [], devices: [{ id: "device-A" }] },
      {
        groups: new Set<string>(),
        userGroups: new Set<string>(),
        devices: new Set(["device-Z"]),
      },
    );

    expect(patch?.assign).toEqual({ groups: [], userGroups: [], devices: ["device-Z"] });
    expect(patch?.unassign).toEqual({ groups: [], userGroups: [], devices: ["device-A"] });
  });
});
