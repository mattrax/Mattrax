import { describe, expect, it } from "vite-plus/test";
import type { AuditEvent } from "~/lib/api/api";
import { describeEvent } from "~/lib/audit/audit-details";

const NOW = "2026-12-29T00:00:00.000Z";

const sync = (data: object) =>
  ({
    id: "aud_01JXXXXXXXXXXXXXXXXXXXXXXX",
    at: NOW,
    tenant: "tnt_01J00000000000000000000000",
    summary: "Device synced",
    origin: null,
    outcome: { type: "success" },
    actor: { type: "device", device: "dev_1", platform: "apple" },
    kind: "device.sync",
    data,
  }) as AuditEvent;

describe("describeEvent", () => {
  it("does not repeat the acting device or its platform in the data", () => {
    const blocks = describeEvent(
      sync({ device: "dev_1", platform: "apple", applied: 3, facts: [], failures: [] }),
    );
    const labels = blocks.flatMap((block) => (block.type === "fields" ? block.fields : []));
    expect(labels.map((item) => item.label)).toEqual(["Settings applied"]);
  });

  it("keeps the device when it is a different one from the actor", () => {
    const blocks = describeEvent(
      sync({ device: "dev_2", platform: "apple", applied: 3, facts: [], failures: [] }),
    );
    const labels = blocks.flatMap((block) => (block.type === "fields" ? block.fields : []));
    expect(labels.map((item) => item.label)).toEqual(["Device", "Platform", "Settings applied"]);
  });

  it("lists each failed setting and each fact that changed", () => {
    const blocks = describeEvent(
      sync({
        device: "dev_1",
        platform: "apple",
        applied: 3,
        facts: [{ name: "os.version", before: "17.4", after: "18.0" }],
        failures: [
          { setting: "wifi.ssid", code: "MDMErrorDomain 12021", message: "Not supported" },
        ],
      }),
    );
    const lists = blocks.flatMap((block) => (block.type === "list" ? [block] : []));
    expect(lists.map((list) => list.items.map((item) => item.primary))).toEqual([
      ["wifi.ssid"],
      ["os.version"],
    ]);
    expect(lists[0].items[0].secondary).toEqual(["MDMErrorDomain 12021: Not supported"]);
    expect(lists[1].items[0].secondary).toEqual(["17.4 → 18.0"]);
  });

  it("says when nothing failed or changed", () => {
    const blocks = describeEvent(
      sync({ device: "dev_1", platform: "apple", applied: 0, facts: [], failures: [] }),
    );
    const lists = blocks.flatMap((block) => (block.type === "list" ? [block] : []));
    expect(lists.map((list) => list.empty)).toEqual(["None failed", "No facts changed"]);
  });
});
