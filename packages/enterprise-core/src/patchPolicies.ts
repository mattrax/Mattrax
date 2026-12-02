import { and, eq, inArray } from "drizzle-orm";
import { Effect } from "effect";
import {
  effectivePatchTargetVersion,
  patchComplianceState,
  patchPolicyScopeApplies,
  sameApplicationBundle,
} from "@mattrax/enterprise-domain";
import type { PatchComplianceState } from "@mattrax/enterprise-domain";
import type { EnterpriseDb } from "./db.ts";
import * as s from "./schema.ts";

/**
 * Patch state for every device a tenant's enabled patch policies reach.
 *
 * This is the shared read model behind the dashboard patch dataset and the
 * dynamic-group patch criteria. It delegates every decision to the pure patch
 * engine in enterprise-domain: target resolution, include/exclude scope,
 * version comparison and the compliance state are not reimplemented here.
 *
 * Callers may pass a device id subset (a single dynamic-group check-in) or omit
 * it for a fleet-wide dashboard/report snapshot.
 */
export type PatchDeviceState = {
  readonly deviceId: string;
  readonly policyId: string;
  readonly policyName: string;
  readonly applicationId: string;
  readonly applicationName: string;
  readonly bundleId: string;
  readonly platform: "apple" | "win" | "android";
  readonly state: PatchComplianceState;
  readonly installedVersion: string | null;
  readonly targetVersion: string | null;
  readonly hasUpdateAvailable: boolean;
  readonly inventoryReported: boolean;
};

type AssignmentRow = typeof s.patchPolicyAssignment.$inferSelect;
type InstallerRow = typeof s.applicationInstaller.$inferSelect;
type InventoryRow = typeof s.deviceApplication.$inferSelect;

const EMPTY_ASSIGNMENTS: ReadonlyArray<AssignmentRow> = [];
const EMPTY_INSTALLERS: ReadonlyArray<InstallerRow> = [];

export const loadPatchDeviceStates = (
  db: Pick<EnterpriseDb, "select">,
  organizationId: string,
  options: { readonly deviceIds?: ReadonlyArray<string> } = {},
): Effect.Effect<ReadonlyArray<PatchDeviceState>, unknown> =>
  Effect.gen(function* () {
    const deviceIds = options.deviceIds ? [...new Set(options.deviceIds)] : undefined;

    if (deviceIds && deviceIds.length === 0) return [];

    const policies = yield* db
      .select()
      .from(s.patchPolicy)
      .where(
        and(eq(s.patchPolicy.organizationId, organizationId), eq(s.patchPolicy.enabled, true)),
      );

    if (policies.length === 0) return [];

    const policyIds = policies.map((policy) => policy.id);
    const applicationIds = [...new Set(policies.map((policy) => policy.applicationId))];

    const assignments = yield* db
      .select()
      .from(s.patchPolicyAssignment)
      .where(
        and(
          eq(s.patchPolicyAssignment.organizationId, organizationId),
          inArray(s.patchPolicyAssignment.patchPolicyId, policyIds),
        ),
      );
    const applications = yield* db
      .select()
      .from(s.application)
      .where(
        and(
          eq(s.application.organizationId, organizationId),
          inArray(s.application.id, applicationIds),
        ),
      );
    const installers = yield* db
      .select()
      .from(s.applicationInstaller)
      .where(
        and(
          eq(s.applicationInstaller.organizationId, organizationId),
          inArray(s.applicationInstaller.applicationId, applicationIds),
        ),
      );
    const devices = deviceIds
      ? yield* db
          .select()
          .from(s.device)
          .where(and(eq(s.device.organizationId, organizationId), inArray(s.device.id, deviceIds)))
      : yield* db.select().from(s.device).where(eq(s.device.organizationId, organizationId));

    if (devices.length === 0) return [];

    const deviceIdList = devices.map((device) => device.id);
    const memberships = yield* db
      .select({ groupId: s.groupDevice.groupId, deviceId: s.groupDevice.deviceId })
      .from(s.groupDevice)
      .where(inArray(s.groupDevice.deviceId, deviceIdList));
    const inventory = yield* db
      .select()
      .from(s.deviceApplication)
      .where(
        and(
          eq(s.deviceApplication.organizationId, organizationId),
          inArray(s.deviceApplication.deviceId, deviceIdList),
        ),
      );

    const assignmentsByPolicy = new Map<string, AssignmentRow[]>();
    for (const assignment of assignments) {
      const list = assignmentsByPolicy.get(assignment.patchPolicyId) ?? [];
      list.push(assignment);
      assignmentsByPolicy.set(assignment.patchPolicyId, list);
    }

    const applicationById = new Map(
      applications.map((application) => [application.id, application]),
    );
    const installersByApplication = new Map<string, InstallerRow[]>();
    for (const installer of installers) {
      const list = installersByApplication.get(installer.applicationId) ?? [];
      list.push(installer);
      installersByApplication.set(installer.applicationId, list);
    }

    const groupsByDevice = new Map<string, Set<string>>();
    for (const membership of memberships) {
      const groups = groupsByDevice.get(membership.deviceId) ?? new Set<string>();
      groups.add(membership.groupId);
      groupsByDevice.set(membership.deviceId, groups);
    }

    const inventoryByDevice = new Map<string, InventoryRow[]>();
    for (const row of inventory) {
      const list = inventoryByDevice.get(row.deviceId) ?? [];
      list.push(row);
      inventoryByDevice.set(row.deviceId, list);
    }

    const policiesWithAssignments = policies.map((policy) => ({
      ...policy,
      assignments: assignmentsByPolicy.get(policy.id) ?? EMPTY_ASSIGNMENTS,
    }));

    const states: PatchDeviceState[] = [];

    for (const device of devices) {
      const groupIds = groupsByDevice.get(device.id) ?? new Set<string>();
      const applicable = policiesWithAssignments.filter((policy) =>
        patchPolicyScopeApplies(policy.assignments, { deviceId: device.id, groupIds }),
      );

      if (applicable.length === 0) continue;

      // One winner per application, matching configuration policy resolution:
      // priority, then the most recently updated policy, then id.
      const winners = new Map<string, (typeof applicable)[number]>();
      for (const policy of applicable) {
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

      const deviceInventory = inventoryByDevice.get(device.id) ?? [];
      const inventoryReported = deviceInventory.length > 0 || device.inventoryUpdatedAt != null;

      for (const policy of winners.values()) {
        const application = applicationById.get(policy.applicationId);

        if (!application) continue;

        const appInstallers = installersByApplication.get(application.id) ?? EMPTY_INSTALLERS;
        const platformInstallers = appInstallers.filter(
          (installer) => installer.platform === policy.platform,
        );
        const targetVersion = effectivePatchTargetVersion({
          targetVersion: policy.targetVersion,
          installerVersions: platformInstallers.map((installer) => installer.version),
        });
        const bundleIds = [
          ...new Set(
            [application.bundleId, ...appInstallers.map((installer) => installer.bundleId)].flatMap(
              (bundleId) => {
                const trimmed = bundleId?.trim();
                return trimmed ? [trimmed] : [];
              },
            ),
          ),
        ];
        const installed = deviceInventory.find((row) =>
          bundleIds.some((bundleId) =>
            sameApplicationBundle(policy.platform, bundleId, row.bundleId),
          ),
        );
        const installedVersion = installed?.version ?? installed?.shortVersion ?? null;
        const state = patchComplianceState({
          inventoryReported,
          applicationFound: installed != null,
          version: installedVersion,
          hasUpdateAvailable: installed?.hasUpdateAvailable ?? false,
          targetVersion,
          minimumVersion: policy.minimumVersion,
          allowDowngrade: policy.allowDowngrade,
          patchUnknown: policy.patchUnknown,
        });

        states.push({
          deviceId: device.id,
          policyId: policy.id,
          policyName: policy.name,
          applicationId: application.id,
          applicationName: application.name,
          bundleId: installed?.bundleId ?? bundleIds[0] ?? application.id,
          platform: policy.platform,
          state,
          installedVersion,
          targetVersion,
          hasUpdateAvailable: installed?.hasUpdateAvailable ?? false,
          inventoryReported,
        });
      }
    }

    return states;
  });
