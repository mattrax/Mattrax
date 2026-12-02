import { describe, expect, it } from "vitest";
import {
  emptyWindowsUpdateRingDraft,
  windowsUpdateRingDraftFrom,
  windowsUpdateRingPayloadFromDraft,
  windowsUpdateRingProblem,
  windowsUpdateRingSummary,
  windowsUpdateRingTarget,
} from "./windows-update-ring";

const now = new Date("2026-11-20T12:00:00.000Z");

const payload = {
  qualityDeferralDays: 5,
  qualityDeadlineDays: 3,
  qualityGraceDays: 2,
  qualityPauseUntil: null,
  featureTargetVersion: "24H2",
  featureTargetProduct: "Windows 11",
  featureDeferralDays: 10,
  featureDeadlineDays: 7,
  featureGraceDays: 1,
  featureRolloutStartAt: null,
  featurePauseUntil: null,
  driverMode: "defer" as const,
  expediteKbId: "KB5040442",
  expediteStartsAt: "2026-11-18T00:00:00.000Z",
  expediteEndsAt: "2026-11-25T00:00:00.000Z",
  expediteDeadlineDays: 1,
};

describe("windows update ring form", () => {
  it("round-trips a stored ring through the draft and back", () => {
    const draft = windowsUpdateRingDraftFrom(payload);

    expect(draft.featureTargetVersion).toBe("24H2");
    expect(draft.featureTargetProduct).toBe("Windows 11");
    expect(draft.driverMode).toBe("defer");
    expect(draft.expediteKbId).toBe("KB5040442");

    expect(windowsUpdateRingPayloadFromDraft(draft)).toEqual(payload);
  });

  it("treats a blank date as no date and an empty target as none", () => {
    const draft = {
      ...emptyWindowsUpdateRingDraft(),
      featureTargetVersion: "  ",
      featureTargetProduct: "Windows 11",
      qualityPauseUntil: "",
    };

    expect(windowsUpdateRingPayloadFromDraft(draft)).toMatchObject({
      qualityPauseUntil: null,
      featureTargetVersion: null,
      // The product is retained so validation can explain the mismatch
      // instead of silently dropping the operator's other field.
      featureTargetProduct: "Windows 11",
    });
  });

  it("validates cross-field target rules", () => {
    const draft = {
      ...emptyWindowsUpdateRingDraft(),
      featureTargetVersion: "24H2",
    };

    expect(windowsUpdateRingProblem(draft, now)).toBe(
      "Set both a feature-update target version and product, or neither.",
    );
  });

  it("rejects an unknown release marker and a past expedite window", () => {
    const unknown = {
      ...emptyWindowsUpdateRingDraft(),
      featureTargetVersion: "99H9",
      featureTargetProduct: "Windows 11",
    };

    expect(windowsUpdateRingProblem(unknown, now)).toContain("not a known Windows release marker");

    const expired = {
      ...emptyWindowsUpdateRingDraft(),
      expediteKbId: "KB5040442",
      expediteStartsAt: "2026-11-01T00:00",
      expediteEndsAt: "2026-11-10T00:00",
      expediteDeadlineDays: "1",
    };

    expect(windowsUpdateRingProblem(expired, now)).toBe(
      "The expedited window is already over. Choose a future end date.",
    );
  });

  it("rejects a partial expedite window and out-of-range days", () => {
    const partial = {
      ...emptyWindowsUpdateRingDraft(),
      expediteKbId: "KB5040442",
    };

    expect(windowsUpdateRingProblem(partial, now)).toContain(
      "Set the KB number, start and end of an expedited window",
    );

    expect(
      windowsUpdateRingProblem(
        { ...emptyWindowsUpdateRingDraft(), qualityDeferralDays: "31" },
        now,
      ),
    ).toBe("Quality deferral is at most 30 days.");

    expect(
      windowsUpdateRingProblem(
        { ...emptyWindowsUpdateRingDraft(), featureDeferralDays: "lots" },
        now,
      ),
    ).toBe("Feature deferral must be a whole number of days.");
  });

  it("summarises the target, drivers and an active expedite", () => {
    const summary = windowsUpdateRingSummary(windowsUpdateRingDraftFrom(payload), now).join(" ");

    expect(summary).toContain("Feature updates are pinned to Windows 11 24H2.");
    expect(summary).toContain("Drivers are excluded from quality updates.");
    expect(summary).toContain("KB5040442 is expediting the quality ring");
    expect(windowsUpdateRingTarget(windowsUpdateRingDraftFrom(payload))).toBe("Windows 11 24H2");
  });
});
