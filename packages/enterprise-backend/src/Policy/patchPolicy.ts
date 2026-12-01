import { ApplicationId, DeviceId, GroupId, PatchPolicyId, PatchUpdateId } from "@mattrax/crypto";
import { and, asc, eq, inArray } from "drizzle-orm";
import { Effect } from "effect";
import {
  PATCH_COMPLIANCE_STATE_LABELS,
  PATCH_POLICY_LIMITS,
  effectivePatchTargetVersion,
  normalisePatchVersion,
  patchComplianceState,
  patchPolicyCapability,
  patchPolicyProblem,
  patchPolicyScopeApplies,
  patchStateNeedsUpdate,
  patchTargetUnreachableDetail,
  planPatchUpdates,
  sameApplicationBundle,
  summarisePatchCompliance,
  updatedAtSatisfiesPrecondition,
} from "@mattrax/enterprise-domain";
import type {
  CreatePatchPolicyRequest,
  DevicePatchStatusResponse,
  PatchComplianceState,
  PatchDeviceCompliance,
  PatchPatchPolicyRequest,
  PatchPolicyAssignmentInfo,
  PatchPolicyAssignmentTarget,
  PatchPolicyDetail,
  PatchPolicyInfo,
  PatchPolicyListResponse,
  PatchUpdateStatus,
  QueuePatchPolicyUpdatesRequest,
  QueuePatchPolicyUpdatesResult,
  UpdatedAtPrecondition,
} from "@mattrax/enterprise-domain";
import { schema as s } from "../schema.ts";
import type { EnterpriseDb } from "../schema.ts";

/**
 * Tenant-scoped persistence and compliance for third-party patch policies.
 *
 * The application catalogue stays the source of installers and the device
 * application inventory stays the source of truth for what is installed. This
 * module only joins the two: resolve which devices a policy reaches, compare
 * their reported version with the policy target, and record an idempotent
 * update request. It never calls the MDM command queue; the HTTP handler does
 * that through the existing application install path so uninstall provenance,
 * command de-duplication and inventory reconciliation stay in one place.
 */

type PolicyRow = typeof s.patchPolicy.$inferSelect;
type AssignmentRow = typeof s.patchPolicyAssignment.$inferSelect;
type ApplicationRow = typeof s.application.$inferSelect;
type InstallerRow = typeof s.applicationInstaller.$inferSelect;
type DeviceRow = typeof s.device.$inferSelect;
type InventoryRow = typeof s.deviceApplication.$inferSelect;

type PolicyContext = {
  readonly policy: PolicyRow;
  readonly application: ApplicationRow;
  readonly installers: ReadonlyArray<InstallerRow>;
  readonly assignments: ReadonlyArray<AssignmentRow>;
};

const iso = (value: Date | null | undefined): string | null => (value ? value.toISOString() : null);

const loadPolicy = (
  db: EnterpriseDb,
  organizationId: string,
  policyId: string,
): Effect.Effect<PolicyRow | undefined, unknown> =>
  Effect.gen(function* () {
    const rows = yield* db
      .select()
      .from(s.patchPolicy)
      .where(and(eq(s.patchPolicy.id, policyId), eq(s.patchPolicy.organizationId, organizationId)))
      .limit(1);

    return rows[0];
  });

const loadContext = (
  db: EnterpriseDb,
  organizationId: string,
  policy: PolicyRow,
): Effect.Effect<PolicyContext | undefined, unknown> =>
  Effect.gen(function* () {
    const applications = yield* db
      .select()
      .from(s.application)
      .where(
        and(
          eq(s.application.id, policy.applicationId),
          eq(s.application.organizationId, organizationId),
        ),
      )
      .limit(1);
    const application = applications[0];

    if (!application) return undefined;

    const installers = yield* db
      .select()
      .from(s.applicationInstaller)
      .where(
        and(
          eq(s.applicationInstaller.applicationId, application.id),
          eq(s.applicationInstaller.organizationId, organizationId),
        ),
      )
      .orderBy(asc(s.applicationInstaller.priority));
    const assignments = yield* db
      .select()
      .from(s.patchPolicyAssignment)
      .where(
        and(
          eq(s.patchPolicyAssignment.patchPolicyId, policy.id),
          eq(s.patchPolicyAssignment.organizationId, organizationId),
        ),
      );

    return { policy, application, installers, assignments };
  });

const applicationBundleIds = (context: PolicyContext): ReadonlyArray<string> => [
  ...new Set(
    [
      context.application.bundleId,
      ...context.installers.map((installer) => installer.bundleId),
    ].flatMap((bundleId) => {
      const trimmed = bundleId?.trim();

      return trimmed ? [trimmed] : [];
    }),
  ),
];

const installerVersions = (context: PolicyContext): ReadonlyArray<string | null | undefined> =>
  context.installers.flatMap((installer) =>
    installer.platform === context.policy.platform ? [installer.version] : [],
  );

const targetVersion = (context: PolicyContext): string | null =>
  effectivePatchTargetVersion({
    targetVersion: context.policy.targetVersion,
    installerVersions: installerVersions(context),
  });

/**
 * Devices the policy include/exclude assignments resolve to.
 *
 * Only the groups named by the policy are read for candidate discovery. A
 * second bounded read supplies each candidate device group memberships so a
 * group exclude (including one the include set does not name) vetoes delivery
 * exactly as policy resolution does.
 */
const scopeDevices = (
  db: EnterpriseDb,
  organizationId: string,
  assignments: ReadonlyArray<AssignmentRow>,
): Effect.Effect<
  {
    readonly devices: ReadonlyArray<DeviceRow>;
    readonly groupIdsByDevice: ReadonlyMap<string, ReadonlySet<string>>;
  },
  unknown
> =>
  Effect.gen(function* () {
    const directDeviceIds = [
      ...new Set(
        assignments.flatMap((assignment) =>
          assignment.targetType === "device" ? [assignment.targetId] : [],
        ),
      ),
    ];
    const groupIds = [
      ...new Set(
        assignments.flatMap((assignment) =>
          assignment.targetType === "group" ? [assignment.targetId] : [],
        ),
      ),
    ];

    const members =
      groupIds.length === 0
        ? []
        : yield* db
            .select({ groupId: s.groupDevice.groupId, deviceId: s.groupDevice.deviceId })
            .from(s.groupDevice)
            .where(inArray(s.groupDevice.groupId, groupIds));

    const candidateIds = [
      ...new Set([...directDeviceIds, ...members.map((member) => member.deviceId)]),
    ];

    if (candidateIds.length === 0)
      return { devices: [], groupIdsByDevice: new Map<string, ReadonlySet<string>>() };

    const devices = yield* db
      .select()
      .from(s.device)
      .where(
        and(
          eq(s.device.organizationId, organizationId),
          eq(s.device.status, "enrolled"),
          inArray(s.device.id, candidateIds),
        ),
      );
    const memberships = yield* db
      .select({ groupId: s.groupDevice.groupId, deviceId: s.groupDevice.deviceId })
      .from(s.groupDevice)
      .where(inArray(s.groupDevice.deviceId, candidateIds));

    const groupIdsByDevice = new Map<string, Set<string>>();

    for (const membership of memberships) {
      const groups = groupIdsByDevice.get(membership.deviceId) ?? new Set<string>();

      groups.add(membership.groupId);
      groupIdsByDevice.set(membership.deviceId, groups);
    }

    return {
      devices: devices.filter((device) =>
        patchPolicyScopeApplies(assignments, {
          deviceId: device.id,
          groupIds: groupIdsByDevice.get(device.id) ?? new Set<string>(),
        }),
      ),
      groupIdsByDevice,
    };
  });

const inventoryForDevices = (
  db: EnterpriseDb,
  organizationId: string,
  deviceIds: ReadonlyArray<string>,
): Effect.Effect<ReadonlyMap<string, ReadonlyArray<InventoryRow>>, unknown> =>
  Effect.gen(function* () {
    if (deviceIds.length === 0) return new Map();

    const rows = yield* db
      .select()
      .from(s.deviceApplication)
      .where(
        and(
          eq(s.deviceApplication.organizationId, organizationId),
          inArray(s.deviceApplication.deviceId, deviceIds),
        ),
      );
    const byDevice = new Map<string, InventoryRow[]>();

    for (const row of rows) {
      const list = byDevice.get(row.deviceId) ?? [];

      list.push(row);
      byDevice.set(row.deviceId, list);
    }

    return byDevice;
  });

const matchInventory = (
  context: PolicyContext,
  rows: ReadonlyArray<InventoryRow> | undefined,
  bundleIds: ReadonlyArray<string>,
): InventoryRow | undefined =>
  rows?.find((row) =>
    bundleIds.some((bundleId) =>
      sameApplicationBundle(context.policy.platform, bundleId, row.bundleId),
    ),
  );

type Evaluation = {
  readonly states: ReadonlyArray<PatchComplianceState>;
  readonly devices: ReadonlyArray<PatchDeviceCompliance>;
  readonly target: string | null;
  readonly targetReachable: boolean;
  readonly targetReachableDetail: string | null;
};

const evaluatePolicy = (
  db: EnterpriseDb,
  organizationId: string,
  context: PolicyContext,
  options: { readonly deviceIds?: ReadonlySet<string>; readonly includeDevices?: boolean } = {},
): Effect.Effect<Evaluation, unknown> =>
  Effect.gen(function* () {
    const scope = yield* scopeDevices(db, organizationId, context.assignments);
    const devices = options.deviceIds
      ? scope.devices.filter((device) => options.deviceIds!.has(device.id))
      : scope.devices;
    const inventory = yield* inventoryForDevices(
      db,
      organizationId,
      devices.map((device) => device.id),
    );
    const bundleIds = applicationBundleIds(context);
    const target = targetVersion(context);
    const unreachable = patchTargetUnreachableDetail(target, installerVersions(context));
    const updates =
      options.includeDevices === false
        ? []
        : yield* db
            .select()
            .from(s.patchUpdate)
            .where(
              and(
                eq(s.patchUpdate.patchPolicyId, context.policy.id),
                eq(s.patchUpdate.organizationId, organizationId),
              ),
            );
    const updateByDevice = new Map(updates.map((row) => [row.deviceId, row]));

    const states: PatchComplianceState[] = [];
    const deviceRows: PatchDeviceCompliance[] = [];

    for (const device of devices) {
      const rows = inventory.get(device.id);
      const installed = matchInventory(context, rows, bundleIds);
      const reportedVersion = installed?.version ?? installed?.shortVersion ?? null;
      const state = patchComplianceState({
        // A device proves inventory by having rows, or by the DMTF/DDM
        // inventory timestamp Apple writes. A device with neither is unknown,
        // not silently "not installed".
        inventoryReported: (rows?.length ?? 0) > 0 || device.inventoryUpdatedAt != null,
        applicationFound: installed != null,
        version: reportedVersion,
        hasUpdateAvailable: installed?.hasUpdateAvailable ?? false,
        targetVersion: target,
        minimumVersion: context.policy.minimumVersion,
        allowDowngrade: context.policy.allowDowngrade,
        patchUnknown: context.policy.patchUnknown,
      });
      const update = updateByDevice.get(device.id);

      states.push(state);

      if (options.includeDevices === false) continue;

      deviceRows.push({
        deviceId: DeviceId.fromParam(device.id),
        deviceName: device.name,
        platform: context.policy.platform,
        osEdition: device.osEdition,
        lastSeenAt: iso(device.lastSeenAt),
        reportedVersion,
        inventoryReported: (rows?.length ?? 0) > 0 || device.inventoryUpdatedAt != null,
        hasUpdateAvailable: installed?.hasUpdateAvailable ?? false,
        state,
        stateLabel: PATCH_COMPLIANCE_STATE_LABELS[state],
        update:
          update == null
            ? null
            : {
                id: PatchUpdateId.fromParam(update.id),
                // Inventory is the only proof an update landed; a queued row
                // on a now-compliant device is shown as succeeded.
                status: state === "current" ? ("succeeded" as PatchUpdateStatus) : update.status,
                fromVersion: update.fromVersion,
                targetVersion: update.targetVersion,
                requestedAt: update.createdAt.toISOString(),
                deferUntil: iso(update.deferUntil),
                deadline: update.deadline.toISOString(),
                attemptCount: update.attemptCount,
                detail: update.detail,
              },
      });
    }

    deviceRows.sort(
      (left, right) =>
        left.state.localeCompare(right.state) || left.deviceName.localeCompare(right.deviceName),
    );

    return {
      states,
      devices: deviceRows,
      target,
      targetReachable: unreachable === null,
      targetReachableDetail: unreachable,
    };
  });

const toPolicyInfo = (context: PolicyContext, evaluation: Evaluation): PatchPolicyInfo => ({
  id: PatchPolicyId.fromParam(context.policy.id),
  name: context.policy.name,
  applicationId: ApplicationId.fromParam(context.application.id),
  applicationName: context.application.name,
  platform: context.policy.platform,
  minimumVersion: context.policy.minimumVersion,
  targetVersion: context.policy.targetVersion,
  effectiveTargetVersion: evaluation.target,
  allowDowngrade: context.policy.allowDowngrade,
  patchUnknown: context.policy.patchUnknown,
  delivery: context.policy.delivery,
  action: context.policy.action,
  deferralDays: context.policy.deferralDays,
  deadlineDays: context.policy.deadlineDays,
  retryLimit: context.policy.retryLimit,
  enabled: context.policy.enabled,
  priority: context.policy.priority,
  counts: summarisePatchCompliance(evaluation.states),
  targetReachable: evaluation.targetReachable,
  targetReachableDetail: evaluation.targetReachableDetail,
  createdAt: context.policy.createdAt.toISOString(),
  updatedAt: context.policy.updatedAt.toISOString(),
});

const assignmentInfo = (
  assignments: ReadonlyArray<AssignmentRow>,
  deviceNames: ReadonlyMap<string, string>,
  groupNames: ReadonlyMap<string, string>,
): ReadonlyArray<PatchPolicyAssignmentInfo> =>
  assignments
    .map((assignment) =>
      assignment.targetType === "device"
        ? {
            targetType: "device" as const,
            targetId: DeviceId.fromParam(assignment.targetId),
            mode: assignment.mode,
            name: deviceNames.get(assignment.targetId) ?? "Deleted device",
          }
        : {
            targetType: "group" as const,
            targetId: GroupId.fromParam(assignment.targetId),
            mode: assignment.mode,
            name: groupNames.get(assignment.targetId) ?? "Deleted group",
          },
    )
    .sort((left, right) => left.name.localeCompare(right.name));

export const listPatchPolicies = (
  db: EnterpriseDb,
  organizationId: string,
): Effect.Effect<PatchPolicyListResponse, unknown> =>
  Effect.gen(function* () {
    const policies = yield* db
      .select()
      .from(s.patchPolicy)
      .where(eq(s.patchPolicy.organizationId, organizationId))
      .orderBy(asc(s.patchPolicy.name))
      .limit(PATCH_POLICY_LIMITS.maxPoliciesPerTenant);

    const infos: PatchPolicyInfo[] = [];

    for (const policy of policies) {
      const context = yield* loadContext(db, organizationId, policy);

      if (!context) continue;

      const evaluation = yield* evaluatePolicy(db, organizationId, context, {
        includeDevices: false,
      });

      infos.push(toPolicyInfo(context, evaluation));
    }

    return {
      policies: infos,
      limits: { maxPolicies: PATCH_POLICY_LIMITS.maxPoliciesPerTenant },
    };
  });

export const getPatchPolicyDetail = (
  db: EnterpriseDb,
  organizationId: string,
  policyId: string,
): Effect.Effect<PatchPolicyDetail | null, unknown> =>
  Effect.gen(function* () {
    const policy = yield* loadPolicy(db, organizationId, policyId);

    if (!policy) return null;

    const context = yield* loadContext(db, organizationId, policy);

    if (!context) return null;

    const evaluation = yield* evaluatePolicy(db, organizationId, context);

    const deviceIds = context.assignments
      .filter((assignment) => assignment.targetType === "device")
      .map((assignment) => assignment.targetId);
    const groupIds = context.assignments
      .filter((assignment) => assignment.targetType === "group")
      .map((assignment) => assignment.targetId);
    const devices =
      deviceIds.length === 0
        ? []
        : yield* db
            .select({ id: s.device.id, name: s.device.name })
            .from(s.device)
            .where(
              and(eq(s.device.organizationId, organizationId), inArray(s.device.id, deviceIds)),
            );
    const groups =
      groupIds.length === 0
        ? []
        : yield* db
            .select({ id: s.enterpriseGroup.id, name: s.enterpriseGroup.name })
            .from(s.enterpriseGroup)
            .where(
              and(
                eq(s.enterpriseGroup.organizationId, organizationId),
                inArray(s.enterpriseGroup.id, groupIds),
              ),
            );

    const allDevices = evaluation.devices;
    const truncated = allDevices.length > PATCH_POLICY_LIMITS.maxDeviceRows;

    return {
      policy: toPolicyInfo(context, evaluation),
      assignments: [
        ...assignmentInfo(
          context.assignments,
          new Map(devices.map((device) => [device.id, device.name])),
          new Map(groups.map((group) => [group.id, group.name])),
        ),
      ],
      devices: allDevices.slice(0, PATCH_POLICY_LIMITS.maxDeviceRows),
      truncated,
      capability: patchPolicyCapability(context.policy.platform),
    };
  });

type AssignmentTarget = PatchPolicyAssignmentTarget;

const uniqueAssignments = (
  targets: ReadonlyArray<AssignmentTarget>,
): ReadonlyArray<AssignmentTarget> => {
  const unique = new Map<string, AssignmentTarget>();

  for (const target of targets)
    unique.set(target.targetType + ":" + target.targetId, {
      ...target,
      mode: target.mode ?? "include",
    });

  return [...unique.values()];
};

const missingAssignmentTarget = (
  db: EnterpriseDb,
  organizationId: string,
  targets: ReadonlyArray<AssignmentTarget>,
): Effect.Effect<string | null, unknown> =>
  Effect.gen(function* () {
    const deviceIds = [
      ...new Set(
        targets.flatMap((target) => (target.targetType === "device" ? [target.targetId] : [])),
      ),
    ];
    const groupIds = [
      ...new Set(
        targets.flatMap((target) => (target.targetType === "group" ? [target.targetId] : [])),
      ),
    ];
    const devices =
      deviceIds.length === 0
        ? []
        : yield* db
            .select({ id: s.device.id })
            .from(s.device)
            .where(
              and(eq(s.device.organizationId, organizationId), inArray(s.device.id, deviceIds)),
            );
    const groups =
      groupIds.length === 0
        ? []
        : yield* db
            .select({ id: s.enterpriseGroup.id })
            .from(s.enterpriseGroup)
            .where(
              and(
                eq(s.enterpriseGroup.organizationId, organizationId),
                inArray(s.enterpriseGroup.id, groupIds),
              ),
            );
    const foundDevices = new Set(devices.map((device) => device.id));
    const foundGroups = new Set(groups.map((group) => group.id));

    for (const target of targets) {
      const found = target.targetType === "device" ? foundDevices : foundGroups;

      if (!found.has(target.targetId))
        return (
          (target.targetType === "device" ? "Device " : "Group ") +
          target.targetId +
          " was not found in this tenant."
        );
    }

    return null;
  });

type TransactionWriter = Parameters<Parameters<EnterpriseDb["transaction"]>[0]>[0];

const replaceAssignments = (
  tx: TransactionWriter,
  organizationId: string,
  policyId: string,
  targets: ReadonlyArray<AssignmentTarget>,
  now: Date,
) =>
  Effect.gen(function* () {
    yield* tx
      .delete(s.patchPolicyAssignment)
      .where(
        and(
          eq(s.patchPolicyAssignment.patchPolicyId, policyId),
          eq(s.patchPolicyAssignment.organizationId, organizationId),
        ),
      );

    if (targets.length > 0)
      yield* tx.insert(s.patchPolicyAssignment).values(
        uniqueAssignments(targets).map((target) => ({
          patchPolicyId: policyId,
          organizationId,
          targetType: target.targetType,
          targetId: target.targetId,
          mode: target.mode ?? "include",
          createdAt: now,
        })),
      );
  });

type DraftInput = {
  readonly name: string;
  readonly minimumVersion?: string | null;
  readonly targetVersion?: string | null;
  readonly allowDowngrade?: boolean;
  readonly patchUnknown?: boolean;
  readonly delivery?: string;
  readonly action?: string;
  readonly deferralDays?: number;
  readonly deadlineDays?: number;
  readonly retryLimit?: number;
  readonly enabled?: boolean;
  readonly priority?: number;
  readonly assignmentCount?: number;
};

const draftValues = (input: DraftInput) => ({
  name: input.name.trim(),
  minimumVersion: normalisePatchVersion(input.minimumVersion),
  targetVersion: normalisePatchVersion(input.targetVersion),
  allowDowngrade: input.allowDowngrade ?? false,
  patchUnknown: input.patchUnknown ?? false,
  delivery: (input.delivery ?? "automatic") as PolicyRow["delivery"],
  action: (input.action ?? "enforce") as PolicyRow["action"],
  deferralDays: input.deferralDays ?? 0,
  deadlineDays: input.deadlineDays ?? 7,
  retryLimit: input.retryLimit ?? 2,
  enabled: input.enabled ?? true,
  priority: input.priority ?? 0,
});

const problemFor = (input: DraftInput): string | null =>
  patchPolicyProblem({
    name: input.name,
    minimumVersion: input.minimumVersion,
    targetVersion: input.targetVersion,
    action: input.action ?? "enforce",
    delivery: input.delivery ?? "automatic",
    deferralDays: input.deferralDays ?? 0,
    deadlineDays: input.deadlineDays ?? 7,
    retryLimit: input.retryLimit ?? 2,
    priority: input.priority ?? 0,
    assignmentCount: input.assignmentCount ?? 0,
  });

export const createPatchPolicy = (
  db: EnterpriseDb,
  organizationId: string,
  accountId: string,
  input: CreatePatchPolicyRequest,
  now: Date,
): Effect.Effect<
  { readonly id: string } | { readonly problem: string } | { readonly applicationNotFound: true },
  unknown
> =>
  Effect.gen(function* () {
    const applications = yield* db
      .select()
      .from(s.application)
      .where(
        and(
          eq(s.application.id, input.applicationId),
          eq(s.application.organizationId, organizationId),
        ),
      )
      .limit(1);
    const application = applications[0];

    if (!application) return { applicationNotFound: true as const };

    const installerVersionsForTarget = yield* db
      .select({ version: s.applicationInstaller.version })
      .from(s.applicationInstaller)
      .where(
        and(
          eq(s.applicationInstaller.applicationId, application.id),
          eq(s.applicationInstaller.organizationId, organizationId),
          eq(s.applicationInstaller.platform, application.platform),
        ),
      );
    const resolvedTarget = effectivePatchTargetVersion({
      targetVersion: input.targetVersion,
      installerVersions: installerVersionsForTarget.map((installer) => installer.version),
    });

    if (!resolvedTarget && !normalisePatchVersion(input.minimumVersion))
      return {
        problem:
          "Enter a target version or minimum version, or add a catalogue installer that carries a version.",
      };

    const assignments = uniqueAssignments(input.assignments ?? []);
    const problem = problemFor({
      name: input.name,
      minimumVersion: input.minimumVersion,
      targetVersion: input.targetVersion,
      allowDowngrade: input.allowDowngrade,
      patchUnknown: input.patchUnknown,
      delivery: input.delivery,
      action: input.action,
      deferralDays: input.deferralDays,
      deadlineDays: input.deadlineDays,
      retryLimit: input.retryLimit,
      enabled: input.enabled,
      priority: input.priority,
      assignmentCount: assignments.length,
    });

    if (problem) return { problem };

    const existing = yield* db
      .select({ id: s.patchPolicy.id })
      .from(s.patchPolicy)
      .where(eq(s.patchPolicy.organizationId, organizationId))
      .limit(PATCH_POLICY_LIMITS.maxPoliciesPerTenant + 1);

    if (existing.length >= PATCH_POLICY_LIMITS.maxPoliciesPerTenant)
      return {
        problem:
          "This tenant already has the maximum of " +
          PATCH_POLICY_LIMITS.maxPoliciesPerTenant +
          " patch policies.",
      };

    const missing = yield* missingAssignmentTarget(db, organizationId, assignments);

    if (missing) return { problem: missing };

    const id = PatchPolicyId.make();
    const values = draftValues({
      name: input.name,
      minimumVersion: input.minimumVersion,
      targetVersion: input.targetVersion,
      allowDowngrade: input.allowDowngrade,
      patchUnknown: input.patchUnknown,
      delivery: input.delivery,
      action: input.action,
      deferralDays: input.deferralDays,
      deadlineDays: input.deadlineDays,
      retryLimit: input.retryLimit,
      enabled: input.enabled,
      priority: input.priority,
    });

    yield* db.transaction((tx) =>
      Effect.gen(function* () {
        yield* tx.insert(s.patchPolicy).values({
          id,
          organizationId,
          applicationId: application.id,
          platform: application.platform,
          ...values,
          createdByAccountId: accountId,
          createdAt: now,
          updatedAt: now,
        });

        yield* replaceAssignments(tx, organizationId, id, assignments, now);
      }),
    );

    return { id };
  });

export const updatePatchPolicy = (
  db: EnterpriseDb,
  organizationId: string,
  policyId: string,
  input: PatchPatchPolicyRequest,
  now: Date,
  precondition: UpdatedAtPrecondition = { _tag: "Missing" },
): Effect.Effect<
  | { readonly notFound: true }
  | { readonly problem: string }
  | { readonly stale: true; readonly current: PolicyRow }
  | { readonly status: "ok"; readonly executableChanged: boolean },
  unknown
> =>
  Effect.gen(function* () {
    const existing = yield* loadPolicy(db, organizationId, policyId);

    if (!existing) return { notFound: true as const };

    const existingContext = yield* loadContext(db, organizationId, existing);

    if (!existingContext) return { notFound: true as const };

    const nextMinimum =
      input.minimumVersion === undefined ? existing.minimumVersion : input.minimumVersion;

    if (
      !normalisePatchVersion(nextMinimum) &&
      (input.targetVersion === undefined || normalisePatchVersion(input.targetVersion) === null)
    ) {
      const target = effectivePatchTargetVersion({
        targetVersion: existing.targetVersion,
        installerVersions: installerVersions(existingContext),
      });

      if (!target)
        return {
          problem:
            "Enter a target version or minimum version, or add a catalogue installer that carries a version.",
        };
    }

    const assignments =
      input.assignments === undefined ? undefined : uniqueAssignments(input.assignments);
    const problem = problemFor({
      name: input.name ?? existing.name,
      minimumVersion:
        input.minimumVersion === undefined ? existing.minimumVersion : input.minimumVersion,
      targetVersion:
        input.targetVersion === undefined ? existing.targetVersion : input.targetVersion,
      allowDowngrade: input.allowDowngrade ?? existing.allowDowngrade,
      patchUnknown: input.patchUnknown ?? existing.patchUnknown,
      delivery: input.delivery ?? existing.delivery,
      action: input.action ?? existing.action,
      deferralDays: input.deferralDays ?? existing.deferralDays,
      deadlineDays: input.deadlineDays ?? existing.deadlineDays,
      retryLimit: input.retryLimit ?? existing.retryLimit,
      enabled: input.enabled ?? existing.enabled,
      priority: input.priority ?? existing.priority,
      assignmentCount: assignments?.length ?? 0,
    });

    if (problem) return { problem };

    if (assignments) {
      const missing = yield* missingAssignmentTarget(db, organizationId, assignments);

      if (missing) return { problem: missing };
    }

    return yield* db.transaction((tx) =>
      Effect.gen(function* () {
        const [current] = yield* tx
          .select()
          .from(s.patchPolicy)
          .where(
            and(eq(s.patchPolicy.id, policyId), eq(s.patchPolicy.organizationId, organizationId)),
          )
          .limit(1)
          .for("update");

        if (!current) return { notFound: true as const };

        if (!updatedAtSatisfiesPrecondition(current.updatedAt, precondition))
          return { stale: true as const, current };

        const values = draftValues({
          name: input.name ?? current.name,
          minimumVersion:
            input.minimumVersion === undefined ? current.minimumVersion : input.minimumVersion,
          targetVersion:
            input.targetVersion === undefined ? current.targetVersion : input.targetVersion,
          allowDowngrade: input.allowDowngrade ?? current.allowDowngrade,
          patchUnknown: input.patchUnknown ?? current.patchUnknown,
          delivery: input.delivery ?? current.delivery,
          action: input.action ?? current.action,
          deferralDays: input.deferralDays ?? current.deferralDays,
          deadlineDays: input.deadlineDays ?? current.deadlineDays,
          retryLimit: input.retryLimit ?? current.retryLimit,
          enabled: input.enabled ?? current.enabled,
          priority: input.priority ?? current.priority,
        });

        yield* tx
          .update(s.patchPolicy)
          .set({ ...values, updatedAt: now })
          .where(
            and(eq(s.patchPolicy.id, policyId), eq(s.patchPolicy.organizationId, organizationId)),
          );

        if (assignments) yield* replaceAssignments(tx, organizationId, policyId, assignments, now);

        const executableChanged =
          current.enabled !== values.enabled ||
          current.action !== values.action ||
          current.delivery !== values.delivery ||
          current.minimumVersion !== values.minimumVersion ||
          current.targetVersion !== values.targetVersion ||
          current.allowDowngrade !== values.allowDowngrade ||
          current.patchUnknown !== values.patchUnknown ||
          current.deferralDays !== values.deferralDays ||
          current.deadlineDays !== values.deadlineDays ||
          current.retryLimit !== values.retryLimit;

        return { status: "ok" as const, executableChanged };
      }),
    );
  });

export const deletePatchPolicy = (
  db: EnterpriseDb,
  organizationId: string,
  policyId: string,
): Effect.Effect<{ readonly deleted: boolean }, unknown> =>
  Effect.gen(function* () {
    const existing = yield* loadPolicy(db, organizationId, policyId);

    if (!existing) return { deleted: false };

    yield* db
      .delete(s.patchPolicy)
      .where(and(eq(s.patchPolicy.id, policyId), eq(s.patchPolicy.organizationId, organizationId)));

    return { deleted: true };
  });

/**
 * Record the update plan for one policy.
 *
 * queuedDeviceIds is the only part the caller acts on: it asks the normal
 * application install path to deliver the catalogue installer to those
 * devices. Everything else is a durable notification/deferral row. A policy
 * whose target no catalogue installer can reach is refused rather than
 * claiming an update the fleet can never install.
 */
export const queuePatchPolicyUpdates = (
  db: EnterpriseDb,
  organizationId: string,
  policyId: string,
  input: QueuePatchPolicyUpdatesRequest,
  now: Date,
): Effect.Effect<
  | { readonly notFound: true }
  | { readonly blocked: true; readonly reason: string }
  | {
      readonly status: "ok";
      readonly result: QueuePatchPolicyUpdatesResult;
      readonly queuedDeviceIds: ReadonlyArray<string>;
      readonly policy: PolicyRow;
      readonly application: ApplicationRow;
    },
  unknown
> =>
  Effect.gen(function* () {
    const policy = yield* loadPolicy(db, organizationId, policyId);

    if (!policy) return { notFound: true as const };

    const context = yield* loadContext(db, organizationId, policy);

    if (!context) return { notFound: true as const };

    const requestedDeviceIds =
      input.deviceIds && input.deviceIds.length > 0 ? new Set(input.deviceIds) : undefined;
    const evaluation = yield* evaluatePolicy(db, organizationId, context, {
      deviceIds: requestedDeviceIds,
    });

    if (!evaluation.targetReachable)
      return {
        blocked: true as const,
        reason:
          evaluation.targetReachableDetail ??
          "No catalogue installer can deliver the target version.",
      };

    const updates = yield* db
      .select()
      .from(s.patchUpdate)
      .where(
        and(
          eq(s.patchUpdate.patchPolicyId, policyId),
          eq(s.patchUpdate.organizationId, organizationId),
        ),
      );
    const existing = new Map<
      string,
      {
        readonly status: PatchUpdateStatus;
        readonly deferUntil: Date | null;
        readonly deadline: Date;
        readonly attemptCount: number;
      }
    >(
      updates.map((row) => [
        row.deviceId,
        {
          status: row.status,
          deferUntil: row.deferUntil,
          deadline: row.deadline,
          attemptCount: row.attemptCount,
        },
      ]),
    );
    const plan = planPatchUpdates({
      policy: {
        action: policy.action,
        delivery: policy.delivery,
        deferralDays: policy.deferralDays,
        deadlineDays: policy.deadlineDays,
        retryLimit: policy.retryLimit,
      },
      targetVersion: evaluation.target,
      candidates: evaluation.devices.map((device) => ({
        deviceId: device.deviceId,
        state: device.state,
        reportedVersion: device.reportedVersion,
      })),
      existing,
      now,
    });

    const result: QueuePatchPolicyUpdatesResult = {
      status: "ok",
      queued: plan.filter((entry) => entry.status === "queued").length,
      deferred: plan.filter((entry) => entry.status === "deferred").length,
      notified: plan.filter((entry) => entry.status === "notified").length,
      skipped: evaluation.states.filter((state) => !patchStateNeedsUpdate(state)).length,
      dryRun: input.dryRun === true,
      message:
        plan.length === 0 && evaluation.states.length === 0
          ? "No devices are in this policy scope."
          : undefined,
    };

    if (input.dryRun === true)
      return {
        status: "ok" as const,
        result,
        queuedDeviceIds: [],
        policy,
        application: context.application,
      };

    const updateByDevice = new Map(updates.map((row) => [row.deviceId, row]));
    const bundleId = applicationBundleIds(context)[0] ?? context.application.id;

    for (const entry of plan) {
      const prior = updateByDevice.get(entry.deviceId);

      if (prior) {
        yield* db
          .update(s.patchUpdate)
          .set({
            status: entry.status,
            fromVersion: entry.fromVersion,
            targetVersion: entry.targetVersion,
            deferUntil: entry.deferUntil,
            deadline: entry.deadline,
            attemptCount: entry.attemptCount,
            lastAttemptAt: entry.status === "queued" ? now : prior.lastAttemptAt,
            detail: entry.reason,
            updatedAt: now,
          })
          .where(eq(s.patchUpdate.id, prior.id));
        continue;
      }

      yield* db.insert(s.patchUpdate).values({
        id: PatchUpdateId.make(),
        organizationId,
        patchPolicyId: policyId,
        applicationId: context.application.id,
        deviceId: entry.deviceId,
        bundleId,
        fromVersion: entry.fromVersion,
        targetVersion: entry.targetVersion,
        status: entry.status,
        deferUntil: entry.deferUntil,
        deadline: entry.deadline,
        attemptCount: entry.attemptCount,
        lastAttemptAt: entry.status === "queued" ? now : null,
        completedAt: null,
        detail: entry.reason,
        createdAt: now,
        updatedAt: now,
      });
    }

    return {
      status: "ok" as const,
      result,
      queuedDeviceIds: plan
        .filter((entry) => entry.status === "queued")
        .map((entry) => entry.deviceId),
      policy,
      application: context.application,
    };
  });

/** Record that a queued update could not be delivered for these devices. */
export const markPatchUpdatesSkipped = (
  db: EnterpriseDb,
  organizationId: string,
  policyId: string,
  deviceIds: ReadonlyArray<string>,
  detail: string,
  now: Date,
): Effect.Effect<void, unknown> =>
  Effect.gen(function* () {
    if (deviceIds.length === 0) return;

    yield* db
      .update(s.patchUpdate)
      .set({ status: "skipped", detail: detail.slice(0, 500), completedAt: now, updatedAt: now })
      .where(
        and(
          eq(s.patchUpdate.organizationId, organizationId),
          eq(s.patchUpdate.patchPolicyId, policyId),
          inArray(s.patchUpdate.deviceId, deviceIds),
        ),
      );
  });

/**
 * Patch status for one device.
 *
 * Policies are resolved per application with the same priority fallback as
 * configuration policies, so two rules that target the same app do not both
 * claim the device.
 */
export const devicePatchStatus = (
  db: EnterpriseDb,
  organizationId: string,
  deviceId: string,
): Effect.Effect<DevicePatchStatusResponse | null, unknown> =>
  Effect.gen(function* () {
    const devices = yield* db
      .select()
      .from(s.device)
      .where(and(eq(s.device.id, deviceId), eq(s.device.organizationId, organizationId)))
      .limit(1);
    const device = devices[0];

    if (!device) return null;

    const policies = yield* db
      .select()
      .from(s.patchPolicy)
      .where(and(eq(s.patchPolicy.organizationId, organizationId), eq(s.patchPolicy.enabled, true)))
      .limit(PATCH_POLICY_LIMITS.maxPoliciesPerTenant);
    const policyIds = policies.map((policy) => policy.id);
    const assignments =
      policyIds.length === 0
        ? []
        : yield* db
            .select()
            .from(s.patchPolicyAssignment)
            .where(
              and(
                eq(s.patchPolicyAssignment.organizationId, organizationId),
                inArray(s.patchPolicyAssignment.patchPolicyId, policyIds),
              ),
            );
    const groups = yield* db
      .select({ groupId: s.groupDevice.groupId })
      .from(s.groupDevice)
      .where(eq(s.groupDevice.deviceId, deviceId));
    const groupIds = new Set(groups.map((group) => group.groupId));
    const byPolicy = new Map<string, AssignmentRow[]>();

    for (const assignment of assignments) {
      const list = byPolicy.get(assignment.patchPolicyId) ?? [];

      list.push(assignment);
      byPolicy.set(assignment.patchPolicyId, list);
    }

    const applicable = policies
      .filter((policy) =>
        patchPolicyScopeApplies(byPolicy.get(policy.id) ?? [], { deviceId, groupIds }),
      )
      .map((policy) => ({
        ...policy,
        assignments: byPolicy.get(policy.id) ?? [],
      }));
    const winners = resolveWinners(applicable, deviceId, groupIds);
    const result = [];

    for (const policy of winners) {
      const context = yield* loadContext(db, organizationId, policy);

      if (!context) continue;

      const evaluation = yield* evaluatePolicy(db, organizationId, context, {
        deviceIds: new Set([deviceId]),
      });
      const row = evaluation.devices[0];

      if (!row) continue;

      result.push({
        policyId: PatchPolicyId.fromParam(policy.id),
        policyName: policy.name,
        applicationId: ApplicationId.fromParam(context.application.id),
        applicationName: context.application.name,
        targetVersion: evaluation.target,
        state: row.state,
        stateLabel: row.stateLabel,
        reportedVersion: row.reportedVersion,
        updateStatus: row.update?.status ?? null,
        deadline: row.update?.deadline ?? null,
      });
    }

    return {
      deviceId: DeviceId.fromParam(device.id),
      deviceName: device.name,
      policies: result,
    };
  });

/** Local winner resolution over rows that already carry their assignments. */
const resolveWinners = <
  T extends {
    readonly id: string;
    readonly applicationId: string;
    readonly priority: number;
    readonly updatedAt: Date;
    readonly assignments: ReadonlyArray<AssignmentRow>;
  },
>(
  policies: ReadonlyArray<T>,
  deviceId: string,
  groupIds: ReadonlySet<string>,
): ReadonlyArray<T> => {
  const winners = new Map<string, T>();

  for (const policy of policies) {
    if (!patchPolicyScopeApplies(policy.assignments, { deviceId, groupIds })) continue;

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

    const updated = policy.updatedAt.getTime() - current.updatedAt.getTime();

    if (updated > 0) {
      winners.set(policy.applicationId, policy);
      continue;
    }

    if (updated < 0) continue;

    if (policy.id.localeCompare(current.id) < 0) winners.set(policy.applicationId, policy);
  }

  return [...winners.values()];
};
