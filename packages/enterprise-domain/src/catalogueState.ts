import { Schema } from "effect";

/**
 * Per-device state for a catalogue application.
 *
 * The feed owns the target release; the device inventory owns what is actually
 * installed. This module joins the two without reading the database so the API,
 * the dynamic-group evaluator and tests all derive the same answer.
 */

export const CATALOGUE_DEVICE_STATES = [
  "current",
  "behind",
  "updating",
  "failed",
  "unknown",
] as const;

export const CatalogueDeviceUpdateState = Schema.Literals(CATALOGUE_DEVICE_STATES);

export type CatalogueDeviceUpdateState = typeof CatalogueDeviceUpdateState.Type;

export const CATALOGUE_DEVICE_STATE_LABELS: Readonly<Record<CatalogueDeviceUpdateState, string>> = {
  current: "Current",
  behind: "Behind",
  updating: "Updating",
  failed: "Failed",
  unknown: "Unknown",
};

export const CatalogueDeviceState = Schema.Struct({
  applicationId: Schema.String,
  titleId: Schema.NullOr(Schema.String),
  methodId: Schema.NullOr(Schema.String),
  applicationName: Schema.String,
  deviceId: Schema.String,
  deviceName: Schema.String,
  platform: Schema.Literals(["apple", "win", "android"]),
  bundleId: Schema.String,
  installedVersion: Schema.NullOr(Schema.String),
  targetVersion: Schema.NullOr(Schema.String),
  state: CatalogueDeviceUpdateState,
  /** True whenever the reported installed version is older than the target. */
  behind: Schema.Boolean,
  inventoryReportedAt: Schema.NullOr(Schema.String),
  lastAttemptAt: Schema.NullOr(Schema.String),
  lastAttemptStatus: Schema.NullOr(Schema.String),
  lastAttemptReason: Schema.NullOr(Schema.String),
});

export type CatalogueDeviceState = typeof CatalogueDeviceState.Type;

export const CatalogueDeviceStateCounts = Schema.Struct({
  total: Schema.Number,
  current: Schema.Number,
  behind: Schema.Number,
  updating: Schema.Number,
  failed: Schema.Number,
  unknown: Schema.Number,
});

export type CatalogueDeviceStateCounts = typeof CatalogueDeviceStateCounts.Type;

export const CatalogueApplicationState = Schema.Struct({
  applicationId: Schema.String,
  titleId: Schema.NullOr(Schema.String),
  methodId: Schema.NullOr(Schema.String),
  applicationName: Schema.String,
  targetVersion: Schema.NullOr(Schema.String),
  counts: CatalogueDeviceStateCounts,
  devices: Schema.Array(CatalogueDeviceState),
});

export type CatalogueApplicationState = typeof CatalogueApplicationState.Type;

/** Tenant roll-up shown on the catalogue and application lists. */
export const CatalogueUsageSummary = Schema.Struct({
  titlesTracked: Schema.Number,
  titlesBehind: Schema.Number,
  devicesTracked: Schema.Number,
  devicesBehind: Schema.Number,
});

export type CatalogueUsageSummary = typeof CatalogueUsageSummary.Type;

/** One install command's outcome, reduced to what the state derivation reads. */
export type CatalogueInstallAttempt = {
  readonly status?: string | null;
  readonly resultStatus?: string | null;
  readonly resultDetail?: string | null;
  readonly at?: Date | string | null;
};

const ACTIVE_ATTEMPT_STATUSES = new Set([
  "queued",
  "pending",
  "sent",
  "in_progress",
  "inprogress",
  "installing",
  "downloading",
]);

const FAILED_ATTEMPT_STATUSES = new Set([
  "failed",
  "error",
  "rejected",
  "expired",
  "canceled",
  "cancelled",
]);

const normalisedStatus = (value: string | null | undefined): string | null => {
  const text = value?.trim().toLowerCase();

  return text ? text.replaceAll(/[\s-]+/g, "_") : null;
};

const versionParts = (value: string | null | undefined): ReadonlyArray<number> | null => {
  const text = value?.trim();

  if (!text) return null;

  const parts = text.match(/\d+/g);

  if (!parts || parts.length === 0) return null;

  return parts.map(Number);
};

/**
 * Compare dotted versions by numeric components. Returns null when either
 * value has no number, which the caller treats as "unknown" rather than as a
 * false version claim.
 */
export const compareCatalogueDeviceVersions = (
  installed: string | null | undefined,
  target: string | null | undefined,
): number | null => {
  const left = versionParts(installed);
  const right = versionParts(target);

  if (!left || !right) return null;

  for (let index = 0; index < Math.max(left.length, right.length); index++) {
    const a = left[index] ?? 0;
    const b = right[index] ?? 0;

    if (a !== b) return a < b ? -1 : 1;
  }

  return 0;
};

const attemptAt = (attempt: CatalogueInstallAttempt | null | undefined): string | null => {
  if (!attempt?.at) return null;

  const date = attempt.at instanceof Date ? attempt.at : new Date(attempt.at);

  return Number.isNaN(date.getTime()) ? null : date.toISOString();
};

const attemptReason = (
  attempt: CatalogueInstallAttempt | null | undefined,
  fallback: string | null,
): string | null => {
  const detail = attempt?.resultDetail?.trim();

  if (detail) return detail.slice(0, 400);

  return fallback;
};

export type CatalogueDeviceStateDerivation = {
  readonly state: CatalogueDeviceUpdateState;
  readonly behind: boolean;
  readonly lastAttemptAt: string | null;
  readonly lastAttemptStatus: string | null;
  readonly lastAttemptReason: string | null;
};

/**
 * Derive the state a device is in for one catalogue title.
 *
 * A queued/in-flight command is "updating" even if inventory is missing; a
 * terminal failure is "failed"; otherwise missing inventory or an uncomparable
 * version is "unknown". Only a usable installed and target version can produce
 * "behind" or "current".
 */
export const deriveCatalogueDeviceState = (input: {
  readonly installedVersion?: string | null;
  readonly targetVersion?: string | null;
  readonly inventoryReportedAt?: Date | string | null;
  readonly lastAttempt?: CatalogueInstallAttempt | null;
}): CatalogueDeviceStateDerivation => {
  const status = normalisedStatus(input.lastAttempt?.status);
  const resultStatus = normalisedStatus(input.lastAttempt?.resultStatus);
  const active =
    (status !== null && ACTIVE_ATTEMPT_STATUSES.has(status)) ||
    (resultStatus !== null && ACTIVE_ATTEMPT_STATUSES.has(resultStatus));
  const failed =
    (status !== null && FAILED_ATTEMPT_STATUSES.has(status)) ||
    (resultStatus !== null && FAILED_ATTEMPT_STATUSES.has(resultStatus));

  const lastAttemptAt = attemptAt(input.lastAttempt);
  const lastAttemptStatus = resultStatus ?? status ?? null;
  const installedVersion = input.installedVersion?.trim() || null;
  const targetVersion = input.targetVersion?.trim() || null;
  const comparison = compareCatalogueDeviceVersions(installedVersion, targetVersion);
  const behind = comparison !== null && comparison < 0;

  if (active)
    return {
      state: "updating",
      behind,
      lastAttemptAt,
      lastAttemptStatus,
      lastAttemptReason: attemptReason(
        input.lastAttempt,
        "An install is queued or in progress for this device.",
      ),
    };

  if (failed)
    return {
      state: "failed",
      behind,
      lastAttemptAt,
      lastAttemptStatus,
      lastAttemptReason: attemptReason(
        input.lastAttempt,
        "The last install attempt did not succeed.",
      ),
    };

  if (!targetVersion)
    return {
      state: "unknown",
      behind: false,
      lastAttemptAt,
      lastAttemptStatus,
      lastAttemptReason: lastAttemptAt
        ? "The catalogue has no target version for this application."
        : null,
    };

  if (!installedVersion)
    return {
      state: "unknown",
      behind: false,
      lastAttemptAt,
      lastAttemptStatus,
      lastAttemptReason:
        lastAttemptAt && lastAttemptStatus === "succeeded"
          ? "The last install reported success, but the device inventory does not list this application yet."
          : "The device has not reported this application in its inventory.",
    };

  if (comparison === null)
    return {
      state: "unknown",
      behind: false,
      lastAttemptAt,
      lastAttemptStatus,
      lastAttemptReason: "The installed or target version cannot be compared.",
    };

  if (behind)
    return {
      state: "behind",
      behind: true,
      lastAttemptAt,
      lastAttemptStatus,
      lastAttemptReason: lastAttemptAt
        ? "The device reported an older version than the current catalogue target."
        : null,
    };

  return {
    state: "current",
    behind: false,
    lastAttemptAt,
    lastAttemptStatus,
    lastAttemptReason: null,
  };
};

export const catalogueDeviceStateCounts = (
  devices: ReadonlyArray<CatalogueDeviceState>,
): CatalogueDeviceStateCounts => {
  const counts = { total: devices.length, current: 0, behind: 0, updating: 0, failed: 0, unknown: 0 };

  for (const device of devices) counts[device.state] += 1;

  return counts;
};

export const catalogueUsageSummary = (
  states: ReadonlyArray<CatalogueDeviceState>,
): CatalogueUsageSummary => ({
  titlesTracked: new Set(states.flatMap((state) => (state.titleId ? [state.titleId] : []))).size,
  titlesBehind: new Set(
    states.flatMap((state) => (state.behind && state.titleId ? [state.titleId] : [])),
  ).size,
  devicesTracked: new Set(states.map((state) => state.deviceId)).size,
  devicesBehind: new Set(
    states.flatMap((state) => (state.behind ? [state.deviceId] : [])),
  ).size,
});
