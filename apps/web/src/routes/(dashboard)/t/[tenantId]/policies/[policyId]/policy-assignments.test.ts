import { describe, expect, it } from "vitest";
import { assignmentChanges } from "./assignments";

describe("assignmentChanges", () => {
  it("keeps an off-page selection and drops the removed page row", () => {
    const changes = assignmentChanges(
      [
        ["device-A", "include"],
        ["device-Z", "include"],
      ],
      new Map([
        ["device-Z", "include"],
        ["device-B", "exclude"],
      ]),
    );

    expect(changes.assign).toEqual([{ id: "device-B", mode: "exclude" }]);
    expect(changes.unassign).toEqual(["device-A"]);
  });
});
