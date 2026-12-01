import {
  WINDOWS_DRIVER_POLICIES,
  windowsUpdatePayloadProblem,
  windowsUpdatePolicyProblem,
  windowsUpdateSettingsFromPayload,
} from "@mattrax/enterprise-domain/client";
import type {
  WindowsUpdateSettings,
  WindowsUpdateSettingsPayload,
} from "@mattrax/enterprise-domain/client";

/**
 * One update ring while it is being edited.
 *
 * Numbers and dates stay as strings so an empty or half-typed field does not
 * become zero or "now" behind the operator's back. The same shape backs the
 * tenant default card and a scoped ring in the policy editor, so both paths
 * validate and serialise identically.
 */
export type WindowsUpdateRingDraft = {
  qualityDeferralDays: string;
  qualityDeadlineDays: string;
  qualityGraceDays: string;
  qualityPauseUntil: string;
  featureTargetVersion: string;
  featureTargetProduct: string;
  featureDeferralDays: string;
  featureDeadlineDays: string;
  featureGraceDays: string;
  featureRolloutStartAt: string;
  featurePauseUntil: string;
  driverMode: (typeof WINDOWS_DRIVER_POLICIES)[number];
  expediteKbId: string;
  expediteStartsAt: string;
  expediteEndsAt: string;
  expediteDeadlineDays: string;
};

export const emptyWindowsUpdateRingDraft = (): WindowsUpdateRingDraft => ({
  qualityDeferralDays: "0",
  qualityDeadlineDays: "0",
  qualityGraceDays: "0",
  qualityPauseUntil: "",
  featureTargetVersion: "",
  featureTargetProduct: "",
  featureDeferralDays: "0",
  featureDeadlineDays: "0",
  featureGraceDays: "0",
  featureRolloutStartAt: "",
  featurePauseUntil: "",
  driverMode: "automatic",
  expediteKbId: "",
  expediteStartsAt: "",
  expediteEndsAt: "",
  expediteDeadlineDays: "0",
});

const pad = (part: number) => String(part).padStart(2, "0");

/** Render an ISO instant for a browser datetime-local input. */
export const localDateTime = (value: string | null) => {
  if (!value) return "";

  const date = new Date(value);
  if (!Number.isFinite(date.getTime())) return "";

  return (
    date.getFullYear() +
    "-" +
    pad(date.getMonth() + 1) +
    "-" +
    pad(date.getDate()) +
    "T" +
    pad(date.getHours()) +
    ":" +
    pad(date.getMinutes())
  );
};

/** A blank datetime-local value means "no date", not "the epoch". */
export const isoDateTime = (value: string) => {
  const trimmed = value.trim();
  if (!trimmed) return null;

  const date = new Date(trimmed);
  return Number.isFinite(date.getTime()) ? date.toISOString() : null;
};

const isDateTime = (value: string) => {
  const trimmed = value.trim();

  if (!trimmed) return true;

  return Number.isFinite(new Date(trimmed).getTime());
};

const numberOrZero = (value: string) => {
  const parsed = Number.parseInt(value || "0", 10);
  return Number.isFinite(parsed) ? parsed : 0;
};

/** Convert a stored ring (wire shape with ISO strings) into a form draft. */
export const windowsUpdateRingDraftFrom = (
  settings: WindowsUpdateSettingsPayload,
): WindowsUpdateRingDraft => ({
  qualityDeferralDays: String(settings.qualityDeferralDays),
  qualityDeadlineDays: String(settings.qualityDeadlineDays),
  qualityGraceDays: String(settings.qualityGraceDays),
  qualityPauseUntil: localDateTime(settings.qualityPauseUntil),
  featureTargetVersion: settings.featureTargetVersion ?? "",
  featureTargetProduct: settings.featureTargetProduct ?? "",
  featureDeferralDays: String(settings.featureDeferralDays),
  featureDeadlineDays: String(settings.featureDeadlineDays),
  featureGraceDays: String(settings.featureGraceDays),
  featureRolloutStartAt: localDateTime(settings.featureRolloutStartAt),
  featurePauseUntil: localDateTime(settings.featurePauseUntil),
  driverMode: settings.driverMode,
  expediteKbId: settings.expediteKbId ?? "",
  expediteStartsAt: localDateTime(settings.expediteStartsAt),
  expediteEndsAt: localDateTime(settings.expediteEndsAt),
  expediteDeadlineDays: String(settings.expediteDeadlineDays ?? 0),
});

/** Convert a form draft into the stored wire shape. */
export const windowsUpdateRingPayloadFromDraft = (
  draft: WindowsUpdateRingDraft,
): WindowsUpdateSettingsPayload => ({
  qualityDeferralDays: numberOrZero(draft.qualityDeferralDays),
  qualityDeadlineDays: numberOrZero(draft.qualityDeadlineDays),
  qualityGraceDays: numberOrZero(draft.qualityGraceDays),
  qualityPauseUntil: isoDateTime(draft.qualityPauseUntil),
  featureTargetVersion: draft.featureTargetVersion.trim() || null,
  featureTargetProduct: draft.featureTargetProduct.trim() || null,
  featureDeferralDays: numberOrZero(draft.featureDeferralDays),
  featureDeadlineDays: numberOrZero(draft.featureDeadlineDays),
  featureGraceDays: numberOrZero(draft.featureGraceDays),
  featureRolloutStartAt: isoDateTime(draft.featureRolloutStartAt),
  featurePauseUntil: isoDateTime(draft.featurePauseUntil),
  driverMode: draft.driverMode,
  expediteKbId: draft.expediteKbId.trim() || null,
  expediteStartsAt: isoDateTime(draft.expediteStartsAt),
  expediteEndsAt: isoDateTime(draft.expediteEndsAt),
  expediteDeadlineDays: draft.expediteKbId.trim() ? numberOrZero(draft.expediteDeadlineDays) : null,
});

const DAY_MS = 24 * 60 * 60 * 1_000;

/**
 * Validate a ring draft before it is saved.
 *
 * The API clamps ranges, but a scoped ring written from the editor should tell
 * the operator what is wrong rather than silently changing the value. Cross-
 * field rules (target product/version together, pause caps, expedite window)
 * come from the same domain function the API uses.
 */
export const windowsUpdateRingProblem = (
  draft: WindowsUpdateRingDraft,
  now: Date = new Date(),
): string | undefined => {
  for (const [label, value] of [
    ["Quality deferral", draft.qualityDeferralDays],
    ["Quality deadline", draft.qualityDeadlineDays],
    ["Quality grace", draft.qualityGraceDays],
    ["Feature deferral", draft.featureDeferralDays],
    ["Feature deadline", draft.featureDeadlineDays],
    ["Feature grace", draft.featureGraceDays],
    ["Expedite deadline", draft.expediteDeadlineDays],
  ] as const) {
    if (!/^\d*$/.test(value.trim())) return label + " must be a whole number of days.";
  }

  for (const [label, value] of [
    ["Quality pause", draft.qualityPauseUntil],
    ["Feature rollout start", draft.featureRolloutStartAt],
    ["Feature pause", draft.featurePauseUntil],
    ["Expedite start", draft.expediteStartsAt],
    ["Expedite end", draft.expediteEndsAt],
  ] as const) {
    if (!isDateTime(value)) return label + " is not a valid date and time.";
  }

  if (numberOrZero(draft.qualityDeferralDays) > 30) return "Quality deferral is at most 30 days.";
  if (numberOrZero(draft.qualityDeadlineDays) > 30) return "Quality deadline is at most 30 days.";
  if (numberOrZero(draft.qualityGraceDays) > 7) return "Quality grace is at most 7 days.";
  if (numberOrZero(draft.featureDeferralDays) > 365) return "Feature deferral is at most 365 days.";
  if (numberOrZero(draft.featureDeadlineDays) > 30) return "Feature deadline is at most 30 days.";
  if (numberOrZero(draft.featureGraceDays) > 7) return "Feature grace is at most 7 days.";
  if (numberOrZero(draft.expediteDeadlineDays) > 30) return "Expedite deadline is at most 30 days.";

  const payload = windowsUpdateRingPayloadFromDraft(draft);
  const partialExpedite = windowsUpdatePayloadProblem(payload);

  if (partialExpedite) return partialExpedite;

  const settings = windowsUpdateSettingsFromPayload(payload);

  if (!settings) return "One of the dates could not be read. Clear it or choose a valid date.";

  return windowsUpdatePolicyProblem(settings, now);
};

/** Short, human-readable summary of what the ring will deliver. */
export const windowsUpdateRingSummary = (
  draft: WindowsUpdateRingDraft,
  now: Date = new Date(),
): ReadonlyArray<string> => {
  const lines: string[] = [];
  const payload = windowsUpdateRingPayloadFromDraft(draft);
  const settings = windowsUpdateSettingsFromPayload(payload);

  if (!settings) return ["This ring has a date that cannot be read."];

  const qualityDeferral = settings.qualityDeferralDays;
  const qualityDeadline = settings.qualityDeadlineDays;
  const featureDeferral = settings.featureDeferralDays;
  const featureDeadline = settings.featureDeadlineDays;

  lines.push(
    qualityDeferral > 0
      ? "Quality updates defer for " +
          qualityDeferral +
          " day" +
          (qualityDeferral === 1 ? "" : "s") +
          "."
      : "Quality updates install as soon as Windows offers them.",
  );

  if (qualityDeadline > 0)
    lines.push(
      "A quality deadline of " +
        qualityDeadline +
        " day" +
        (qualityDeadline === 1 ? "" : "s") +
        " applies, with " +
        settings.qualityGraceDays +
        " day" +
        (settings.qualityGraceDays === 1 ? "" : "s") +
        " of restart grace.",
    );

  if (settings.featureTargetVersion)
    lines.push(
      "Feature updates are pinned to " +
        (settings.featureTargetProduct ?? "Windows") +
        " " +
        settings.featureTargetVersion +
        ".",
    );
  else if (featureDeferral > 0)
    lines.push(
      "Feature updates defer for " +
        featureDeferral +
        " day" +
        (featureDeferral === 1 ? "" : "s") +
        ".",
    );
  else lines.push("Feature updates follow the tenant default cadence.");

  if (featureDeadline > 0)
    lines.push(
      "A feature deadline of " +
        featureDeadline +
        " day" +
        (featureDeadline === 1 ? "" : "s") +
        " applies, with " +
        settings.featureGraceDays +
        " day" +
        (settings.featureGraceDays === 1 ? "" : "s") +
        " of restart grace.",
    );

  lines.push(
    settings.driverMode === "defer"
      ? "Drivers are excluded from quality updates."
      : "Drivers are included in quality updates.",
  );

  if (settings.qualityPauseUntil && settings.qualityPauseUntil > now)
    lines.push(
      "Quality updates are paused until " + settings.qualityPauseUntil.toLocaleString() + ".",
    );

  if (settings.featurePauseUntil && settings.featurePauseUntil > now)
    lines.push(
      "Feature updates are paused until " + settings.featurePauseUntil.toLocaleString() + ".",
    );
  else if (settings.featureRolloutStartAt && settings.featureRolloutStartAt > now)
    lines.push(
      "Feature updates are held until " + settings.featureRolloutStartAt.toLocaleString() + ".",
    );

  if (settings.expedite) {
    const active = settings.expedite.startsAt <= now && now < settings.expedite.endsAt;

    lines.push(
      settings.expedite.kbId +
        (active ? " is expediting" : " will expedite") +
        " the quality ring from " +
        settings.expedite.startsAt.toLocaleString() +
        " to " +
        settings.expedite.endsAt.toLocaleString() +
        ", with a " +
        settings.expedite.deadlineDays +
        " day deadline.",
    );
  }

  return lines;
};

/** Readable target label, or null when the ring does not pin a release. */
export const windowsUpdateRingTarget = (draft: WindowsUpdateRingDraft): string | null => {
  const version = draft.featureTargetVersion.trim();

  if (!version) return null;

  const product = draft.featureTargetProduct.trim();

  return product ? product + " " + version : version;
};

/** Whole days until an instant, rounded up; null when it is not in the future. */
export const daysUntil = (value: string, now: Date = new Date()): number | null => {
  const date = isoDateTime(value);

  if (!date) return null;

  const days = Math.ceil((new Date(date).getTime() - now.getTime()) / DAY_MS);

  return days > 0 ? days : null;
};

export type { WindowsUpdateSettings };
