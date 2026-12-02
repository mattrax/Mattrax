import { ApplicationId, DeviceId, GroupId, PatchPolicyId, PatchUpdateId } from "@mattrax/crypto";
import { Schema } from "effect";
import { ApplicationPlatform } from "./Application.js";
import { compareVersions } from "./applicationInstallers.js";
import { NullableString } from "./Errors.js";
import { PolicyAssignmentMode } from "./Group.js";

/**
 * Patch management for third-party applications.
 *
 * A patch policy names a catalogue application and the version the fleet should
 * run. It borrows the existing assignment/include-exclude model and resolves
 * against the installed-application inventory, so the compliance view and the
 * update queue share one definition of "behind". Delivery goes through the
 * normal application install pipeline; this module only decides who is behind,
 * what version they need and whether the policy should act now.
 */

export const PATCH_POLICY_ACTIONS = ["notify", "defer", "enforce"] as const;
export type PatchPolicyAction = (typeof PATCH_POLICY_ACTIONS)[number];
export const PatchPolicyAction = Schema.Literals(PATCH_POLICY_ACTIONS);

export const PATCH_POLICY_DELIVERIES = ["automatic", "self-service"] as const;
export type PatchPolicyDelivery = (typeof PATCH_POLICY_DELIVERIES)[number];
export const PatchPolicyDelivery = Schema.Literals(PATCH_POLICY_DELIVERIES);

export const PATCH_COMPLIANCE_STATES = [
  "current",
  "update-available",
  "below-minimum",
  "unknown",
  "not-installed",
] as const;
export type PatchComplianceState = (typeof PATCH_COMPLIANCE_STATES)[number];
export const PatchComplianceState = Schema.Literals(PATCH_COMPLIANCE_STATES);

export const PATCH_UPDATE_STATUSES = [
  "notified",
  "deferred",
  "queued",
  "succeeded",
  "failed",
  "skipped",
] as const;
export type PatchUpdateStatus = (typeof PATCH_UPDATE_STATUSES)[number];
export const PatchUpdateStatus = Schema.Literals(PATCH_UPDATE_STATUSES);

export const PATCH_POLICY_ACTION_LABELS: Record<PatchPolicyAction, string> = {
  notify: "Notify only",
  defer: "Defer, then update",
  enforce: "Enforce update",
};

export const PATCH_POLICY_DELIVERY_LABELS: Record<PatchPolicyDelivery, string> = {
  automatic: "Automatic",
  "self-service": "Self Service",
};

export const PATCH_COMPLIANCE_STATE_LABELS: Record<PatchComplianceState, string> = {
  current: "Up to date",
  "update-available": "Update available",
  "below-minimum": "Below minimum",
  unknown: "Unknown",
  "not-installed": "Not installed",
};

export const PATCH_UPDATE_STATUS_LABELS: Record<PatchUpdateStatus, string> = {
  notified: "Notified",
  deferred: "Deferred",
  queued: "Queued",
  succeeded: "Succeeded",
  failed: "Failed",
  skipped: "Skipped",
};

/** Bounds enforced by the API and documented for operators. */
export const PATCH_POLICY_LIMITS = {
  maxPoliciesPerTenant: 100,
  maxAssignmentsPerPolicy: 500,
  maxNameLength: 120,
  maxVersionLength: 64,
  maxDeferralDays: 365,
  maxDeadlineDays: 365,
  maxRetryLimit: 10,
  maxDeviceRows: 500,
} as const;

const VERSION = /^[0-9A-Za-z][0-9A-Za-z.+_-]*(\.[0-9A-Za-z.+_-]+)*$/;

const hasControlCharacter = (value: string): boolean =>
  [...value].some((character) => {
    const code = character.charCodeAt(0);

    return code < 32 || code === 127;
  });

/**
 * Whether a platform can prove a version and queue an update.
 *
 * Honesty matters more than a green tick: Windows always reports
 * hasUpdateAvailable false because OMA-DM carries no vendor update metadata,
 * and only MSI installers can be pushed. Apple and Android report the installed
 * version, but an app with no reachable catalogue installer still cannot be
 * updated automatically.
 */
export type PatchPolicyCapability = {
  /** reported means inventory carries a version; unknown means not. */
  readonly versionReporting: "reported" | "unknown";
  /** How an update reaches the device. */
  readonly updateQueue: "automatic" | "managed-policy" | "manual";
  readonly label: string;
  readonly detail: string;
};

export const patchPolicyCapability = (platform: ApplicationPlatform): PatchPolicyCapability => {
  if (platform === "apple")
    return {
      versionReporting: "reported",
      updateQueue: "automatic",
      label: "Inventory and update commands",
      detail:
        "Apple reports installed versions and Mattrax can queue an install or update through the catalogue installer. The vendor update flag is only a hint; the policy version is authoritative.",
    };

  if (platform === "win")
    return {
      versionReporting: "reported",
      updateQueue: "automatic",
      label: "Inventory and MSI commands",
      detail:
        "Windows reports installed Win32 versions, but OMA-DM can only install MSI packages. A non-MSI installer is detected and reported as non-compliant without a false update promise.",
    };

  return {
    versionReporting: "reported",
    updateQueue: "managed-policy",
    label: "Inventory and managed policy",
    detail:
      "Android reports versions from applicationReports and applies updates by recompiling the device Managed Google Play policy on its next sync. There is no per-app install command.",
  };
};

/** Normalise a version string for display and comparison. */
export const normalisePatchVersion = (value: string | null | undefined): string | null => {
  const trimmed = value?.trim();

  return trimmed ? trimmed : null;
};

const versionProblem = (value: string | null | undefined, label: string): string | null => {
  const version = normalisePatchVersion(value);

  if (!version) return null;

  if (version.length > PATCH_POLICY_LIMITS.maxVersionLength)
    return (
      "The " + label + " must be " + PATCH_POLICY_LIMITS.maxVersionLength + " characters or fewer."
    );

  if (hasControlCharacter(version) || !VERSION.test(version))
    return "The " + label + " must be a version such as 1.2.3 or 24.1.0.";

  return null;
};

/**
 * Validate one draft. Returns one operator-facing problem, or null.
 *
 * Version bounds are checked together so "minimum 2.0, target 1.0" is rejected
 * before a device is ever asked to downgrade by accident.
 */
export const patchPolicyProblem = (input: {
  readonly name: string;
  readonly minimumVersion?: string | null;
  readonly targetVersion?: string | null;
  readonly action: string;
  readonly delivery: string;
  readonly deferralDays?: number | null;
  readonly deadlineDays?: number | null;
  readonly retryLimit?: number | null;
  readonly priority?: number | null;
  readonly assignmentCount?: number | null;
}): string | null => {
  const name = input.name.trim();

  if (!name) return "Enter a name for the patch policy.";
  if (name.length > PATCH_POLICY_LIMITS.maxNameLength)
    return "The name must be " + PATCH_POLICY_LIMITS.maxNameLength + " characters or fewer.";

  if (!Schema.is(PatchPolicyAction)(input.action)) return "Choose what the policy does.";
  if (!Schema.is(PatchPolicyDelivery)(input.delivery)) return "Choose a delivery method.";

  const minimum = normalisePatchVersion(input.minimumVersion);
  const target = normalisePatchVersion(input.targetVersion);
  const minimumProblem = versionProblem(minimum, "minimum version");

  if (minimumProblem) return minimumProblem;

  const targetProblem = versionProblem(target, "target version");

  if (targetProblem) return targetProblem;

  if (minimum && target && compareVersions(minimum, target) > 0)
    return "The minimum version cannot be higher than the target version.";

  const days = (value: number | null | undefined, label: string, max: number, floor: number) => {
    if (value === undefined || value === null) return null;
    if (!Number.isInteger(value) || value < floor || value > max)
      return "The " + label + " must be a whole number from " + floor + " to " + max + ".";

    return null;
  };

  const deferralProblem = days(
    input.deferralDays,
    "deferral period in days",
    PATCH_POLICY_LIMITS.maxDeferralDays,
    0,
  );

  if (deferralProblem) return deferralProblem;

  const deadlineProblem = days(
    input.deadlineDays,
    "update deadline in days",
    PATCH_POLICY_LIMITS.maxDeadlineDays,
    1,
  );

  if (deadlineProblem) return deadlineProblem;

  const retryProblem = days(input.retryLimit, "retry limit", PATCH_POLICY_LIMITS.maxRetryLimit, 0);

  if (retryProblem) return retryProblem;

  if (input.priority !== undefined && input.priority !== null && !Number.isInteger(input.priority))
    return "The priority must be a whole number.";

  if (
    input.assignmentCount !== undefined &&
    input.assignmentCount !== null &&
    input.assignmentCount > PATCH_POLICY_LIMITS.maxAssignmentsPerPolicy
  )
    return (
      "A policy can be scoped to at most " +
      PATCH_POLICY_LIMITS.maxAssignmentsPerPolicy +
      " device or group targets."
    );

  return null;
};

export const PatchPolicyAssignmentTarget = Schema.Struct({
  targetType: Schema.Literals(["device", "group"]),
  targetId: Schema.Union([DeviceId.schema, GroupId.schema]),
  mode: Schema.optional(PolicyAssignmentMode),
});

export type PatchPolicyAssignmentTarget = typeof PatchPolicyAssignmentTarget.Type;

export const PatchPolicyAssignmentInfo = Schema.Struct({
  targetType: Schema.Literals(["device", "group"]),
  targetId: Schema.Union([DeviceId.schema, GroupId.schema]),
  mode: PolicyAssignmentMode,
  /** Device or group display name, resolved for the editor. */
  name: Schema.String,
});

export type PatchPolicyAssignmentInfo = typeof PatchPolicyAssignmentInfo.Type;

export const PatchComplianceCounts = Schema.Struct({
  total: Schema.Number,
  current: Schema.Number,
  updateAvailable: Schema.Number,
  belowMinimum: Schema.Number,
  unknown: Schema.Number,
  notInstalled: Schema.Number,
  compliant: Schema.Number,
  nonCompliant: Schema.Number,
});

export type PatchComplianceCounts = typeof PatchComplianceCounts.Type;

export const PatchPolicyInfo = Schema.Struct({
  id: PatchPolicyId.schema,
  name: Schema.String,
  applicationId: ApplicationId.schema,
  applicationName: Schema.String,
  platform: ApplicationPlatform,
  minimumVersion: Schema.optional(NullableString),
  targetVersion: Schema.optional(NullableString),
  effectiveTargetVersion: Schema.optional(NullableString),
  allowDowngrade: Schema.Boolean,
  patchUnknown: Schema.Boolean,
  delivery: PatchPolicyDelivery,
  action: PatchPolicyAction,
  deferralDays: Schema.Number,
  deadlineDays: Schema.Number,
  retryLimit: Schema.Number,
  enabled: Schema.Boolean,
  priority: Schema.Number,
  counts: PatchComplianceCounts,
  targetReachable: Schema.Boolean,
  targetReachableDetail: Schema.optional(NullableString),
  createdAt: Schema.String,
  updatedAt: Schema.String,
});

export type PatchPolicyInfo = typeof PatchPolicyInfo.Type;

export const PatchDeviceCompliance = Schema.Struct({
  deviceId: DeviceId.schema,
  deviceName: Schema.String,
  platform: ApplicationPlatform,
  osEdition: Schema.optional(NullableString),
  lastSeenAt: Schema.optional(NullableString),
  reportedVersion: Schema.optional(NullableString),
  inventoryReported: Schema.Boolean,
  hasUpdateAvailable: Schema.Boolean,
  state: PatchComplianceState,
  stateLabel: Schema.String,
  update: Schema.optional(
    Schema.NullOr(
      Schema.Struct({
        id: PatchUpdateId.schema,
        status: PatchUpdateStatus,
        fromVersion: Schema.optional(NullableString),
        targetVersion: Schema.optional(NullableString),
        requestedAt: Schema.String,
        deferUntil: Schema.optional(NullableString),
        deadline: Schema.String,
        attemptCount: Schema.Number,
        detail: Schema.optional(NullableString),
      }),
    ),
  ),
});

export type PatchDeviceCompliance = typeof PatchDeviceCompliance.Type;

export const PatchPolicyDetail = Schema.Struct({
  policy: PatchPolicyInfo,
  assignments: Schema.Array(PatchPolicyAssignmentInfo),
  devices: Schema.Array(PatchDeviceCompliance),
  truncated: Schema.Boolean,
  capability: Schema.Struct({
    versionReporting: Schema.Literals(["reported", "unknown"]),
    updateQueue: Schema.Literals(["automatic", "managed-policy", "manual"]),
    label: Schema.String,
    detail: Schema.String,
  }),
});

export type PatchPolicyDetail = typeof PatchPolicyDetail.Type;

export const PatchPolicyListResponse = Schema.Struct({
  policies: Schema.Array(PatchPolicyInfo),
  limits: Schema.Struct({ maxPolicies: Schema.Number }),
});

export type PatchPolicyListResponse = typeof PatchPolicyListResponse.Type;

export const CreatePatchPolicyRequest = Schema.Struct({
  name: Schema.String,
  applicationId: ApplicationId.schema,
  minimumVersion: Schema.optional(NullableString),
  targetVersion: Schema.optional(NullableString),
  allowDowngrade: Schema.optional(Schema.Boolean),
  patchUnknown: Schema.optional(Schema.Boolean),
  delivery: Schema.optional(PatchPolicyDelivery),
  action: Schema.optional(PatchPolicyAction),
  deferralDays: Schema.optional(Schema.Number),
  deadlineDays: Schema.optional(Schema.Number),
  retryLimit: Schema.optional(Schema.Number),
  enabled: Schema.optional(Schema.Boolean),
  priority: Schema.optional(Schema.Number),
  assignments: Schema.optional(
    Schema.Array(PatchPolicyAssignmentTarget).check(
      Schema.isMaxLength(PATCH_POLICY_LIMITS.maxAssignmentsPerPolicy),
    ),
  ),
});

export type CreatePatchPolicyRequest = typeof CreatePatchPolicyRequest.Type;

export const PatchPatchPolicyRequest = Schema.Struct({
  /** The policy updatedAt when the caller loaded it; a mismatch is a 412. */
  expectedUpdatedAt: Schema.optional(Schema.String),
  name: Schema.optional(Schema.String),
  minimumVersion: Schema.optional(NullableString),
  targetVersion: Schema.optional(NullableString),
  allowDowngrade: Schema.optional(Schema.Boolean),
  patchUnknown: Schema.optional(Schema.Boolean),
  delivery: Schema.optional(PatchPolicyDelivery),
  action: Schema.optional(PatchPolicyAction),
  deferralDays: Schema.optional(Schema.Number),
  deadlineDays: Schema.optional(Schema.Number),
  retryLimit: Schema.optional(Schema.Number),
  enabled: Schema.optional(Schema.Boolean),
  priority: Schema.optional(Schema.Number),
  /** Replaces the assignment set when supplied. Omit to keep it unchanged. */
  assignments: Schema.optional(
    Schema.Array(PatchPolicyAssignmentTarget).check(
      Schema.isMaxLength(PATCH_POLICY_LIMITS.maxAssignmentsPerPolicy),
    ),
  ),
});

export type PatchPatchPolicyRequest = typeof PatchPatchPolicyRequest.Type;

export const QueuePatchPolicyUpdatesRequest = Schema.Struct({
  /** Limit the queue to these devices; omitted means every outdated device. */
  deviceIds: Schema.optional(
    Schema.Array(DeviceId.schema).check(Schema.isMaxLength(PATCH_POLICY_LIMITS.maxDeviceRows)),
  ),
  /** Report what would happen without writing update rows or sending commands. */
  dryRun: Schema.optional(Schema.Boolean),
});

export type QueuePatchPolicyUpdatesRequest = typeof QueuePatchPolicyUpdatesRequest.Type;

export const QueuePatchPolicyUpdatesResult = Schema.Struct({
  status: Schema.Literal("ok"),
  queued: Schema.Number,
  deferred: Schema.Number,
  notified: Schema.Number,
  skipped: Schema.Number,
  dryRun: Schema.Boolean,
  message: Schema.optional(Schema.String),
});

export type QueuePatchPolicyUpdatesResult = typeof QueuePatchPolicyUpdatesResult.Type;

export const DevicePatchStatusResponse = Schema.Struct({
  deviceId: DeviceId.schema,
  deviceName: Schema.String,
  policies: Schema.Array(
    Schema.Struct({
      policyId: PatchPolicyId.schema,
      policyName: Schema.String,
      applicationId: ApplicationId.schema,
      applicationName: Schema.String,
      targetVersion: Schema.optional(NullableString),
      state: PatchComplianceState,
      stateLabel: Schema.String,
      reportedVersion: Schema.optional(NullableString),
      updateStatus: Schema.optional(Schema.NullOr(PatchUpdateStatus)),
      deadline: Schema.optional(NullableString),
    }),
  ),
});

export type DevicePatchStatusResponse = typeof DevicePatchStatusResponse.Type;

/**
 * Include/exclude scope for one device, mirroring restricted software and
 * policy resolution: a direct device exclusion is final, and a direct include
 * wins over a group exclusion.
 */
export const patchPolicyScopeApplies = (
  assignments: ReadonlyArray<{
    readonly targetType: string;
    readonly targetId: string;
    readonly mode: string;
  }>,
  input: { readonly deviceId: string; readonly groupIds: ReadonlySet<string> },
): boolean => {
  let directInclude = false;
  let directExclude = false;
  let groupInclude = false;
  let groupExclude = false;

  for (const assignment of assignments) {
    if (assignment.targetType === "device") {
      if (assignment.targetId !== input.deviceId) continue;

      if (assignment.mode === "exclude") directExclude = true;
      else directInclude = true;
    } else if (assignment.targetType === "group") {
      if (!input.groupIds.has(assignment.targetId)) continue;

      if (assignment.mode === "exclude") groupExclude = true;
      else groupInclude = true;
    }
  }

  if (directExclude) return false;

  return directInclude || (groupInclude && !groupExclude);
};

/** The version a policy compares against, using the newest installer if unset. */
export const effectivePatchTargetVersion = (input: {
  readonly targetVersion?: string | null;
  readonly installerVersions: ReadonlyArray<string | null | undefined>;
}): string | null => {
  const explicit = normalisePatchVersion(input.targetVersion);

  if (explicit) return explicit;

  let highest: string | null = null;

  for (const version of input.installerVersions) {
    const candidate = normalisePatchVersion(version);

    if (candidate && (highest === null || compareVersions(candidate, highest) > 0))
      highest = candidate;
  }

  return highest;
};

/** Why the catalogue cannot reach the target version, or null when it can. */
export const patchTargetUnreachableDetail = (
  targetVersion: string | null,
  installerVersions: ReadonlyArray<string | null | undefined>,
): string | null => {
  if (!targetVersion) return null;

  const versions = installerVersions.flatMap((version) => {
    const normalised = normalisePatchVersion(version);

    return normalised === null ? [] : [normalised];
  });

  if (versions.some((version) => compareVersions(version, targetVersion) >= 0)) return null;

  if (versions.length === 0)
    return (
      "No catalogue installer carries a version, so " +
      targetVersion +
      " cannot be delivered automatically."
    );

  const newest = versions.sort((left, right) => compareVersions(right, left))[0];

  return (
    "The newest catalogue installer is " +
    newest +
    ", below the " +
    targetVersion +
    " target. Add a newer installer or lower the target."
  );
};

/** One device inventory evidence for a policy application. */
export const patchComplianceState = (input: {
  readonly inventoryReported: boolean;
  readonly applicationFound: boolean;
  readonly version?: string | null;
  readonly hasUpdateAvailable?: boolean;
  readonly targetVersion?: string | null;
  readonly minimumVersion?: string | null;
  readonly allowDowngrade?: boolean;
  readonly patchUnknown?: boolean;
}): PatchComplianceState => {
  if (!input.inventoryReported) return "unknown";
  if (!input.applicationFound) return "not-installed";

  const version = normalisePatchVersion(input.version);
  const target = normalisePatchVersion(input.targetVersion);
  const minimum = normalisePatchVersion(input.minimumVersion);

  if (!version) return input.patchUnknown && (target ?? minimum) ? "update-available" : "unknown";

  if (minimum && compareVersions(version, minimum) < 0) return "below-minimum";

  if (target) {
    const compared = compareVersions(version, target);

    if (compared < 0) return "update-available";

    // A newer installed build is compliant unless the policy explicitly allows
    // a downgrade to the target.
    if (compared > 0 && input.allowDowngrade) return "update-available";
  }

  if (input.hasUpdateAvailable) return "update-available";

  return "current";
};

export const patchStateNeedsUpdate = (state: PatchComplianceState): boolean =>
  state === "update-available" || state === "below-minimum";

export const summarisePatchCompliance = (
  states: ReadonlyArray<PatchComplianceState>,
): PatchComplianceCounts => {
  let current = 0;
  let updateAvailable = 0;
  let belowMinimum = 0;
  let unknown = 0;
  let notInstalled = 0;

  for (const state of states) {
    if (state === "current") current += 1;
    else if (state === "update-available") updateAvailable += 1;
    else if (state === "below-minimum") belowMinimum += 1;
    else if (state === "unknown") unknown += 1;
    else notInstalled += 1;
  }

  return {
    total: states.length,
    current,
    updateAvailable,
    belowMinimum,
    unknown,
    notInstalled,
    compliant: current,
    nonCompliant: updateAvailable + belowMinimum + unknown + notInstalled,
  };
};

/**
 * Choose the winning patch policy for each application on one device.
 *
 * Higher priority wins; ties fall back to the most recently updated policy and
 * then the lexicographically smallest id, matching policy configuration
 * resolution so the two features explain their winners the same way.
 */
export const resolvePatchPoliciesForDevice = <
  T extends {
    readonly id: string;
    readonly applicationId: string;
    readonly priority: number;
    readonly updatedAt: string | Date;
    readonly enabled: boolean;
    readonly assignments: ReadonlyArray<{
      readonly targetType: string;
      readonly targetId: string;
      readonly mode: string;
    }>;
  },
>(
  policies: ReadonlyArray<T>,
  input: { readonly deviceId: string; readonly groupIds: ReadonlySet<string> },
): ReadonlyArray<T> => {
  const winners = new Map<string, T>();

  for (const policy of policies) {
    if (!policy.enabled) continue;
    if (!patchPolicyScopeApplies(policy.assignments, input)) continue;

    const current = winners.get(policy.applicationId);

    if (!current) {
      winners.set(policy.applicationId, policy);
      continue;
    }

    const priority = policy.priority - current.priority;

    if (priority > 0) {
      winners.set(policy.applicationId, policy);
      continue;
    }

    if (priority < 0) continue;

    const updated = new Date(policy.updatedAt).getTime() - new Date(current.updatedAt).getTime();

    if (updated > 0) {
      winners.set(policy.applicationId, policy);
      continue;
    }

    if (updated < 0) continue;

    if (policy.id.localeCompare(current.id) < 0) winners.set(policy.applicationId, policy);
  }

  return [...winners.values()];
};

export type PatchUpdatePlanStatus = "notified" | "deferred" | "queued";

export type PatchUpdatePlan = {
  readonly deviceId: string;
  readonly status: PatchUpdatePlanStatus;
  readonly fromVersion: string | null;
  readonly targetVersion: string | null;
  readonly deferUntil: Date | null;
  readonly deadline: Date;
  readonly attemptCount: number;
  readonly reason: string;
};

const asDate = (value: Date | string): Date => (value instanceof Date ? value : new Date(value));
const addDays = (date: Date, days: number): Date =>
  new Date(date.getTime() + days * 24 * 60 * 60 * 1000);

const ACTIVE_PATCH_UPDATE_STATUSES: ReadonlySet<PatchUpdateStatus> = new Set([
  "notified",
  "deferred",
  "queued",
]);

/**
 * Decide what to do for each outdated device.
 *
 * The caller persists the plans and, for queued, asks the normal application
 * install path to deliver the catalogue installer. A row that is already
 * notified/deferred/queued is never duplicated: a second queue request is a
 * no-op until the deferral lapses or the update reaches a terminal state.
 */
export const planPatchUpdates = (input: {
  readonly policy: {
    readonly action: PatchPolicyAction;
    readonly delivery: PatchPolicyDelivery;
    readonly deferralDays: number;
    readonly deadlineDays: number;
    readonly retryLimit: number;
  };
  readonly targetVersion: string | null;
  readonly candidates: ReadonlyArray<{
    readonly deviceId: string;
    readonly state: PatchComplianceState;
    readonly reportedVersion?: string | null;
  }>;
  readonly existing?: ReadonlyMap<
    string,
    {
      readonly status: PatchUpdateStatus;
      readonly deferUntil?: Date | string | null;
      readonly deadline?: Date | string | null;
      readonly attemptCount: number;
    }
  >;
  readonly now: Date;
}): ReadonlyArray<PatchUpdatePlan> => {
  const plans: PatchUpdatePlan[] = [];
  const deadline = addDays(input.now, input.policy.deadlineDays);

  for (const candidate of input.candidates) {
    if (!patchStateNeedsUpdate(candidate.state)) continue;

    const existing = input.existing?.get(candidate.deviceId);

    if (existing && ACTIVE_PATCH_UPDATE_STATUSES.has(existing.status)) {
      const deferralElapsed =
        existing.status === "deferred" &&
        existing.deferUntil != null &&
        asDate(existing.deferUntil).getTime() <= input.now.getTime();

      // A queued/notified update whose deadline passed without inventory
      // changing is retried like a failure, bounded by the policy retry cap.
      const overdue =
        existing.deadline != null &&
        asDate(existing.deadline).getTime() <= input.now.getTime();

      if (!deferralElapsed && !overdue) continue;

      if (overdue && existing.attemptCount > input.policy.retryLimit) continue;

      plans.push({
        deviceId: candidate.deviceId,
        status: "queued",
        fromVersion: normalisePatchVersion(candidate.reportedVersion),
        targetVersion: normalisePatchVersion(input.targetVersion),
        deferUntil: null,
        deadline,
        attemptCount: existing.attemptCount + 1,
        reason: deferralElapsed
          ? "The deferral period has elapsed."
          : "The update deadline passed while the device was still behind.",
      });
      continue;
    }

    // Retries are bounded after a terminal failure or a success that did not
    // converge. retryLimit counts retries, so the first attempt is 1.
    if (existing && existing.attemptCount > input.policy.retryLimit) continue;

    const attemptCount = (existing?.attemptCount ?? 0) + 1;

    if (input.policy.delivery === "self-service" || input.policy.action === "notify") {
      plans.push({
        deviceId: candidate.deviceId,
        status: "notified",
        fromVersion: normalisePatchVersion(candidate.reportedVersion),
        targetVersion: normalisePatchVersion(input.targetVersion),
        deferUntil: null,
        deadline,
        attemptCount,
        reason:
          input.policy.delivery === "self-service"
            ? "Self Service delivery waits for the device user to start the update."
            : "The policy notifies without installing automatically.",
      });
      continue;
    }

    if (input.policy.action === "defer" && !existing) {
      const deferralDays = Math.max(0, input.policy.deferralDays);

      if (deferralDays > 0) {
        plans.push({
          deviceId: candidate.deviceId,
          status: "deferred",
          fromVersion: normalisePatchVersion(candidate.reportedVersion),
          targetVersion: normalisePatchVersion(input.targetVersion),
          deferUntil: addDays(input.now, deferralDays),
          deadline,
          attemptCount,
          reason: "Deferred for " + deferralDays + (deferralDays === 1 ? " day." : " days."),
        });
        continue;
      }
    }

    plans.push({
      deviceId: candidate.deviceId,
      status: "queued",
      fromVersion: normalisePatchVersion(candidate.reportedVersion),
      targetVersion: normalisePatchVersion(input.targetVersion),
      deferUntil: null,
      deadline,
      attemptCount,
      reason:
        input.policy.action === "defer"
          ? "The deferral period has elapsed."
          : "The policy enforces the update immediately.",
    });
  }

  return plans;
};
