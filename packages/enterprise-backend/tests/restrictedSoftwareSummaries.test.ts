import { describe, expect, it } from "vitest";
import {
  getRestrictedSoftwareDetail,
  listRestrictedSoftware,
} from "../src/Policy/restrictedSoftware.ts";
import { runEffect } from "./helpers.js";
import {
  assignment,
  device,
  makeTrackedDb,
  rule,
  violation,
} from "./restrictedSoftwareFixtures.js";

describe("restricted software summaries", () => {
  it("computes summaries from only the devices a rule can reach", async () => {
    const { db, selects } = makeTrackedDb({
      restricted_software: [rule(), rule({ id: "rule-2", name: "Group rule" })],
      device: [
        device("device-1", "org-1"),
        device("device-2", "org-1"),
        device("device-3", "org-1"),
        device("device-4", "org-1"),
      ],
      enterprise_group: [{ id: "group-1", organizationId: "org-1", name: "Group" }],
      restricted_software_assignment: [
        assignment(),
        assignment({ restrictedSoftwareId: "rule-2", targetType: "group", targetId: "group-1" }),
      ],
      group_device: [
        { groupId: "group-1", deviceId: "device-2", source: "manual" },
        { groupId: "group-1", deviceId: "device-3", source: "manual" },
      ],
      restricted_software_violation: [
        violation(),
        violation({ id: "violation-2", deviceId: "device-2" }),
        violation({ id: "violation-3", deviceId: "device-3", restrictedSoftwareId: "rule-2" }),
      ],
    });

    const result = await runEffect(listRestrictedSoftware(db, "org-1"));

    const deviceSelects = selects.filter((select) => select.table === "device");

    // device-4 is enrolled but no rule reaches it, so it is never read.
    expect(deviceSelects).toHaveLength(1);
    expect(deviceSelects[0]!.rows.map((row) => row.id).sort()).toEqual([
      "device-1",
      "device-2",
      "device-3",
    ]);
    expect(result.rules.find((row) => row.id === "rule-1")?.assignedDeviceCount).toBe(1);
    expect(result.rules.find((row) => row.id === "rule-1")?.openViolationCount).toBe(2);
    expect(result.rules.find((row) => row.id === "rule-2")?.assignedDeviceCount).toBe(2);
  });

  it("counts exclude-only rules as zero and subtracts exclusions", async () => {
    const { db } = makeTrackedDb({
      restricted_software: [
        rule({ id: "exclude-only", name: "Exclude only" }),
        rule({ id: "group-include-device-exclude", name: "Group include, device exclude" }),
        rule({ id: "group-include-group-exclude", name: "Group include, group exclude" }),
      ],
      device: [
        device("device-1", "org-1"),
        device("device-2", "org-1"),
        device("device-3", "org-1"),
      ],
      enterprise_group: [
        { id: "group-1", organizationId: "org-1", name: "All" },
        { id: "group-2", organizationId: "org-1", name: "Contractors" },
      ],
      group_device: [
        { groupId: "group-1", deviceId: "device-2", source: "manual" },
        { groupId: "group-1", deviceId: "device-3", source: "manual" },
        { groupId: "group-2", deviceId: "device-3", source: "manual" },
      ],
      restricted_software_assignment: [
        assignment({ restrictedSoftwareId: "exclude-only", mode: "exclude" }),
        assignment({
          restrictedSoftwareId: "group-include-device-exclude",
          targetType: "group",
          targetId: "group-1",
        }),
        assignment({
          restrictedSoftwareId: "group-include-device-exclude",
          targetId: "device-2",
          mode: "exclude",
        }),
        assignment({
          restrictedSoftwareId: "group-include-group-exclude",
          targetType: "group",
          targetId: "group-1",
        }),
        assignment({
          restrictedSoftwareId: "group-include-group-exclude",
          targetType: "group",
          targetId: "group-2",
          mode: "exclude",
        }),
      ],
    });

    const result = await runEffect(listRestrictedSoftware(db, "org-1"));
    const byId = new Map(result.rules.map((row) => [String(row.id), row]));

    expect(byId.get("exclude-only")?.assignedDeviceCount).toBe(0);
    // device-2 is directly excluded; only device-3 remains from group-1.
    expect(byId.get("group-include-device-exclude")?.assignedDeviceCount).toBe(1);
    // device-3 is also in the excluded group-2; only device-2 remains.
    expect(byId.get("group-include-group-exclude")?.assignedDeviceCount).toBe(1);
  });

  it("loads only the requested rule's scope for a detail view", async () => {
    const { db, selects } = makeTrackedDb({
      restricted_software: [rule(), rule({ id: "rule-2", name: "Other" })],
      device: [device("device-1", "org-1"), device("device-2", "org-1")],
      restricted_software_assignment: [
        assignment(),
        assignment({ restrictedSoftwareId: "rule-2", targetId: "device-2" }),
      ],
    });

    const detail = await runEffect(getRestrictedSoftwareDetail(db, "org-1", "rule-1"));

    const deviceSelects = selects.filter((select) => select.table === "device");

    // The summary counts and the assignment names both read only this rule's
    // candidate device, never the other rule's device or the whole fleet.
    expect(deviceSelects.map((select) => select.rows.map((row) => row.id).sort())).toEqual([
      ["device-1"],
      ["device-1"],
    ]);
    expect(detail?.rule.assignedDeviceCount).toBe(1);
    expect(detail?.assignments.map((row) => row.targetId)).toEqual(["device-1"]);
  });
});
