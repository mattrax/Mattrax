import { Schema } from "effect";
import { DeviceId, GroupId } from "@mattrax/crypto";
import { describe, expect, it } from "vitest";
import { PatchRestrictedSoftwareAssignmentsRequest } from "@mattrax/enterprise-domain";
import { patchRestrictedSoftwareAssignments } from "../src/Policy/restrictedSoftware.ts";
import { runEffect } from "./helpers.js";
import { device, makeTrackedDb, now, rule } from "./restrictedSoftwareFixtures.js";

describe("restricted software assignment validation", () => {
  it("batches existence checks per target type and deduplicates repeats", async () => {
    const { db, selects } = makeTrackedDb({
      restricted_software: [rule()],
      device: [device("device-1", "org-1"), device("device-2", "org-1")],
      enterprise_group: [{ id: "group-1", organizationId: "org-1", name: "Group" }],
    });

    const result = await runEffect(
      patchRestrictedSoftwareAssignments(
        db,
        "org-1",
        "rule-1",
        {
          assign: [
            { targetType: "device", targetId: DeviceId.fromParam("device-1") },
            { targetType: "device", targetId: DeviceId.fromParam("device-1") },
            { targetType: "device", targetId: DeviceId.fromParam("device-2") },
            { targetType: "group", targetId: GroupId.fromParam("group-1") },
          ],
          unassign: [{ targetType: "device", targetId: DeviceId.fromParam("device-2") }],
        },
        now,
      ),
    );

    expect(result).toEqual({ status: "ok" });

    const deviceSelects = selects.filter((select) => select.table === "device");
    const groupSelects = selects.filter((select) => select.table === "enterprise_group");

    expect(deviceSelects).toHaveLength(1);
    expect(deviceSelects[0]!.rows).toHaveLength(2);
    expect(groupSelects).toHaveLength(1);
    expect(groupSelects[0]!.rows).toHaveLength(1);
    // Assign wins over a simultaneous unassign, and the duplicate device-1
    // target produces one row rather than another round trip.
    expect(
      db.store.restricted_software_assignment
        ?.map((row) => `${row.targetType}:${row.targetId}`)
        .sort(),
    ).toEqual(["device:device-1", "device:device-2", "group:group-1"]);
  });

  it("rejects an oversized payload before the per-target queries", async () => {
    const { db, selects } = makeTrackedDb({ restricted_software: [rule()] });

    const result = await runEffect(
      patchRestrictedSoftwareAssignments(
        db,
        "org-1",
        "rule-1",
        {
          assign: Array.from({ length: 501 }, (_, index) => ({
            targetType: "device" as const,
            targetId: DeviceId.fromParam(`device-${index}`),
          })),
        },
        now,
      ),
    );

    expect(result).toMatchObject({ problem: expect.stringContaining("at most 500") });
    // Only the rule lookup ran; existence checks are skipped entirely.
    expect(selects.filter((select) => select.table === "device")).toHaveLength(0);
    expect(selects.filter((select) => select.table === "enterprise_group")).toHaveLength(0);
    expect(db.store.restricted_software_assignment ?? []).toHaveLength(0);
  });

  it("reports a missing rule before the payload size", async () => {
    const { db } = makeTrackedDb({});

    const result = await runEffect(
      patchRestrictedSoftwareAssignments(
        db,
        "org-1",
        "missing-rule",
        {
          assign: Array.from({ length: 501 }, (_, index) => ({
            targetType: "device" as const,
            targetId: DeviceId.fromParam(`device-${index}`),
          })),
        },
        now,
      ),
    );

    expect(result).toEqual({ notFound: true });
  });

  it("keeps include and exclude entries for the same target distinct", async () => {
    const { db } = makeTrackedDb({
      restricted_software: [rule()],
      device: [device("device-1", "org-1")],
    });

    const result = await runEffect(
      patchRestrictedSoftwareAssignments(
        db,
        "org-1",
        "rule-1",
        {
          assign: [
            { targetType: "device", targetId: DeviceId.fromParam("device-1"), mode: "include" },
            { targetType: "device", targetId: DeviceId.fromParam("device-1"), mode: "exclude" },
          ],
        },
        now,
      ),
    );

    expect(result).toEqual({ status: "ok" });
    // The later entry wins, matching the desired-assignment map semantics.
    expect(db.store.restricted_software_assignment).toMatchObject([
      { targetType: "device", targetId: "device-1", mode: "exclude" },
    ]);
  });

  it("reports the first missing target after the batched existence check", async () => {
    const { db, selects } = makeTrackedDb({
      restricted_software: [rule()],
      device: [device("device-1", "org-1")],
    });

    const result = await runEffect(
      patchRestrictedSoftwareAssignments(
        db,
        "org-1",
        "rule-1",
        {
          assign: [
            { targetType: "device", targetId: DeviceId.fromParam("device-1") },
            { targetType: "device", targetId: DeviceId.fromParam("device-2") },
          ],
        },
        now,
      ),
    );

    expect(result).toMatchObject({
      problem: "Device device-2 was not found in this tenant.",
    });
    expect(selects.filter((select) => select.table === "device")).toHaveLength(1);
    expect(db.store.restricted_software_assignment ?? []).toHaveLength(0);
  });

  it("caps the assignment request schema before the handler runs", () => {
    const target = { targetType: "device" as const, targetId: DeviceId.fromParam("device-1") };
    const oversized = Array.from({ length: 501 }, () => target);

    expect(Schema.is(PatchRestrictedSoftwareAssignmentsRequest)({ assign: oversized })).toBe(false);
    expect(
      Schema.is(PatchRestrictedSoftwareAssignmentsRequest)({ assign: oversized.slice(0, 500) }),
    ).toBe(true);
  });
});
