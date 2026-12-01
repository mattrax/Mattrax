import { Effect } from "effect";
import { describe, expect, it } from "vitest";
import {
  auditCoalesceBucketStart,
  auditCoalesceKey,
  auditCoalesceKeyText,
} from "./audit.ts";

const input = {
  organizationId: "org-1",
  action: "mdm.checkin",
  targetType: "device",
  targetId: "device-1",
  deviceId: "device-1",
  bucketStart: new Date("2026-11-11T10:00:00.000Z"),
  principalId: null,
  certificateFingerprint: "fingerprint-1",
  certificateSerial: "0a1b2c",
  ip: "203.0.113.9",
};

describe("audit coalesce key", () => {
  it("is stable for the same fold key", async () => {
    const first = await Effect.runPromise(auditCoalesceKey(input));
    const second = await Effect.runPromise(auditCoalesceKey({ ...input }));

    expect(first).toMatch(/^[0-9a-f]{64}$/);
    expect(second).toBe(first);
  });

  it("changes when any part of the fold key changes", async () => {
    const base = auditCoalesceKeyText(input);

    for (const changed of [
      { ...input, organizationId: "org-2" },
      { ...input, action: "mdm.status_report" },
      { ...input, targetType: "device_command" },
      { ...input, targetId: "device-2" },
      { ...input, deviceId: "device-2" },
      { ...input, deviceId: null },
      { ...input, bucketStart: new Date("2026-11-11T10:15:00.000Z") },
      { ...input, principalId: "user-1" },
      { ...input, certificateFingerprint: "fingerprint-2" },
      { ...input, certificateSerial: "0a1b2d" },
      { ...input, ip: "203.0.113.10" },
    ])
      expect(auditCoalesceKeyText(changed), JSON.stringify(changed)).not.toBe(base);
  });

  it("cannot be confused by values containing the old separator", () => {
    // A plain separator join maps both of these to "a<sep><sep>b".
    const left = auditCoalesceKeyText({ ...input, targetId: "a\u001f", deviceId: "b" });
    const right = auditCoalesceKeyText({ ...input, targetId: "a", deviceId: "\u001fb" });

    expect(left).not.toBe(right);
  });

  it("aligns buckets to the epoch", () => {
    expect(auditCoalesceBucketStart(new Date("2026-11-11T10:07:31.000Z"), 15 * 60_000)).toEqual(
      new Date("2026-11-11T10:00:00.000Z"),
    );
    expect(auditCoalesceBucketStart(new Date("2026-11-11T10:15:00.000Z"), 15 * 60_000)).toEqual(
      new Date("2026-11-11T10:15:00.000Z"),
    );
  });
});
