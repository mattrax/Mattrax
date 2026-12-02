import { newId } from "@mattrax/crypto";
import { Effect, Schema } from "effect";
import { eq, inArray } from "drizzle-orm";
import { schema } from "@mattrax/enterprise-core";
import {
  POLICY_SNAPSHOT_ENABLED_KEY,
  POLICY_SNAPSHOT_SCOPES_KEY,
  isTenantApplicationObjectKey,
  remapDynamicGroupRuleGroups,
} from "@mattrax/enterprise-domain";
import { syncDirectoryGroupsForTenant, syncGroupInheritance } from "@mattrax/mdm-core";
import type { ParsedBundle } from "./tenantRestore.ts";
import { TenantRestoreError } from "./restoreError.ts";
import type { BackupActor } from "./backup.ts";
import type { EnterpriseOrganization } from "../schema.ts";
import type { TenantRestoreTransaction } from "./tenantRestore.ts";

/** Rows per phase chunk; each chunk is its own transaction for a job. */
export const RESTORE_CHUNK_SIZE = 100;

export const RESTORE_PHASES = [
  "reset",
  "policies",
  "groups",
  "directoryUsers",
  "userAssignments",
  "userGroupAssignments",
  "groupDevices",
  "groupEdges",
  "groupExclusions",
  "groupSync",
  "applications",
  "deviceAssignments",
  "preRegistrations",
  "enrollment",
  "branding",
  "finalize",
] as const;

export type RestorePhase = (typeof RESTORE_PHASES)[number] | "done";

export type RestoreCursor = {
  readonly phase: RestorePhase;
  readonly offset: number;
  readonly preRestoreBackupId: string | null;
  readonly skippedDevices: number;
  readonly skippedDeviceAssignments: number;
  readonly skippedDirectoryLinks: number;
  readonly applicationsWithoutFiles: number;
  /** Inserted membership/assignment rows, for the restore summary. */
  readonly restoredDevices: number;
  readonly restoredDeviceAssignments: number;
};

export const initialRestoreCursor = (preRestoreBackupId: string | null = null): RestoreCursor => ({
  phase: "reset",
  offset: 0,
  preRestoreBackupId,
  skippedDevices: 0,
  skippedDeviceAssignments: 0,
  skippedDirectoryLinks: 0,
  applicationsWithoutFiles: 0,
  restoredDevices: 0,
  restoredDeviceAssignments: 0,
});

export type RestoreStep = {
  readonly cursor: RestoreCursor;
  readonly done: boolean;
  /** Rows this step advanced the phase cursor by, for progress reporting. */
  readonly processed: number;
};

export type RestoreApplyContext = {
  readonly organization: EnterpriseOrganization;
  readonly bundle: ParsedBundle;
  readonly actor: BackupActor;
  readonly timestamp: Date;
  /** Stable seed so replaying a chunk targets the same ids. */
  readonly seed: string;
};

type IdMaps = {
  readonly policies: Map<string, string>;
  readonly groups: Map<string, string>;
  readonly applications: Map<string, string>;
};

const hex8 = (value: number) => (value >>> 0).toString(16).padStart(8, "0");

const fnv1a = (value: string, seed: number): number => {
  let hash = seed >>> 0;

  for (let index = 0; index < value.length; index++) {
    hash ^= value.charCodeAt(index);
    hash = Math.imul(hash, 16777619) >>> 0;
  }

  return hash >>> 0;
};

/**
 * Deterministic id for a reconstructed row. The job id is the seed, so a replayed
 * chunk writes the same primary keys and `INSERT IGNORE` converges instead of
 * inventing duplicates. 96 bits from three independent FNV passes is far beyond
 * the collision budget of one tenant's 10k-row bundle.
 */
export const restoreScopedId = (prefix: string, seed: string, key: string): string => {
  const material = `${seed}\u0000${key}`;

  return (
    prefix +
    hex8(fnv1a(material, 2166136261)) +
    hex8(fnv1a(material, 0x9e3779b9)) +
    hex8(fnv1a(material, 0x85ebca6b))
  );
};

export const restoreIdsFor = (bundle: ParsedBundle, seed: string): IdMaps => ({
  policies: new Map(
    bundle.policies.map((policy) => [
      policy.key,
      restoreScopedId("pl_", seed, `policy:${policy.key}`),
    ]),
  ),
  groups: new Map(
    bundle.groups.map((group) => [group.key, restoreScopedId("gr_", seed, `group:${group.key}`)]),
  ),
  applications: new Map(
    bundle.applications.map((application) => [
      application.key,
      restoreScopedId("ap_", seed, `application:${application.key}`),
    ]),
  ),
});

const userIdFor = (seed: string, email: string) =>
  restoreScopedId("usr_", seed, `user:${email.toLowerCase()}`);

const hashJson = (value: Schema.Json) =>
  Effect.promise(() =>
    crypto.subtle.digest("SHA-256", new TextEncoder().encode(JSON.stringify(value))),
  ).pipe(
    Effect.map((digest) =>
      Array.from(new Uint8Array(digest), (byte) => byte.toString(16).padStart(2, "0")).join(""),
    ),
  );

type DeviceLookup = {
  readonly ids: Set<string>;
  readonly serials: Map<string, string>;
};

const loadDevices = (
  tx: TenantRestoreTransaction,
  organizationId: string,
): Effect.Effect<DeviceLookup, unknown> =>
  Effect.gen(function* () {
    const rows = yield* tx
      .select({ id: schema.device.id, serial: schema.device.serial })
      .from(schema.device)
      .where(eq(schema.device.organizationId, organizationId));

    return {
      ids: new Set(rows.map((row) => row.id)),
      serials: new Map(
        rows.flatMap((row) => (row.serial ? [[row.serial.toLowerCase(), row.id] as const] : [])),
      ),
    };
  });

const resolveDevice = (
  devices: DeviceLookup,
  key: string,
  serial: string | null | undefined,
): string | undefined =>
  (devices.ids.has(key) ? key : undefined) ??
  (serial ? devices.serials.get(serial.toLowerCase()) : undefined);

const loadDirectoryGroupIds = (
  tx: TenantRestoreTransaction,
  organizationId: string,
): Effect.Effect<Set<string>, unknown> =>
  Effect.gen(function* () {
    const rows = yield* tx
      .select({ id: schema.userGroup.id })
      .from(schema.userGroup)
      .where(eq(schema.userGroup.organizationId, organizationId));

    return new Set(rows.map((row) => row.id));
  });

const loadUsersByEmail = (
  tx: TenantRestoreTransaction,
  organizationId: string,
): Effect.Effect<Map<string, string>, unknown> =>
  Effect.gen(function* () {
    const rows = yield* tx
      .select({ id: schema.user.id, email: schema.user.email })
      .from(schema.user)
      .where(eq(schema.user.organizationId, organizationId));

    return new Map(rows.map((row) => [row.email.toLowerCase(), row.id]));
  });

const nextPhase = (phase: RestorePhase): RestorePhase => {
  const index = RESTORE_PHASES.indexOf(phase as (typeof RESTORE_PHASES)[number]);

  return RESTORE_PHASES[index + 1] ?? "done";
};

const advance = (
  cursor: RestoreCursor,
  processed: number,
  delta: Partial<RestoreCursor> = {},
): RestoreStep => ({
  cursor: { ...cursor, ...delta },
  done: false,
  processed,
});

const finishPhase = (
  cursor: RestoreCursor,
  processed: number,
  delta: Partial<RestoreCursor> = {},
): RestoreStep => {
  const phase = nextPhase(cursor.phase);

  return {
    cursor: { ...cursor, ...delta, phase, offset: 0 },
    done: phase === "done",
    processed,
  };
};

/**
 * Execute one bounded chunk of a restore. The caller supplies the transaction,
 * so a job can commit the returned cursor in the same transaction as the rows:
 * a crash either replays the chunk on the same deterministic ids or leaves the
 * previous checkpoint intact.
 */
export const runRestoreStep = (
  tx: TenantRestoreTransaction,
  context: RestoreApplyContext,
  cursor: RestoreCursor,
): Effect.Effect<RestoreStep, unknown> =>
  Effect.gen(function* () {
    const { organization, bundle, timestamp, seed } = context;
    const organizationId = organization.id;
    const ids = restoreIdsFor(bundle, seed);

    if (cursor.phase === "reset") {
      const applications = yield* tx
        .select({ id: schema.application.id })
        .from(schema.application)
        .where(eq(schema.application.organizationId, organizationId));
      const groups = yield* tx
        .select({ id: schema.enterpriseGroup.id })
        .from(schema.enterpriseGroup)
        .where(eq(schema.enterpriseGroup.organizationId, organizationId));
      const policies = yield* tx
        .select({ id: schema.policy.id })
        .from(schema.policy)
        .where(eq(schema.policy.organizationId, organizationId));

      const applicationIds = applications.map((row) => row.id);
      const groupIds = groups.map((row) => row.id);
      const policyIds = policies.map((row) => row.id);

      yield* tx
        .delete(schema.devicePreRegistration)
        .where(eq(schema.devicePreRegistration.organizationId, organizationId));

      if (applicationIds.length > 0) {
        yield* tx
          .delete(schema.applicationGroup)
          .where(inArray(schema.applicationGroup.applicationId, applicationIds));
        yield* tx
          .delete(schema.applicationDevice)
          .where(inArray(schema.applicationDevice.applicationId, applicationIds));
        yield* tx
          .delete(schema.userGroupApplication)
          .where(inArray(schema.userGroupApplication.applicationId, applicationIds));
      }

      if (groupIds.length > 0) {
        yield* tx.delete(schema.groupPolicy).where(inArray(schema.groupPolicy.groupId, groupIds));
        yield* tx.delete(schema.groupDevice).where(inArray(schema.groupDevice.groupId, groupIds));
      }

      if (policyIds.length > 0) {
        yield* tx
          .delete(schema.configuration)
          .where(inArray(schema.configuration.policyId, policyIds));
        yield* tx
          .delete(schema.policyDeployment)
          .where(inArray(schema.policyDeployment.policyId, policyIds));
        yield* tx
          .delete(schema.devicePolicy)
          .where(inArray(schema.devicePolicy.policyId, policyIds));
      }

      yield* tx
        .delete(schema.application)
        .where(eq(schema.application.organizationId, organizationId));
      yield* tx
        .delete(schema.enterpriseGroup)
        .where(eq(schema.enterpriseGroup.organizationId, organizationId));
      yield* tx.delete(schema.policy).where(eq(schema.policy.organizationId, organizationId));

      return finishPhase(cursor, 1);
    }

    if (cursor.phase === "policies") {
      const slice = bundle.policies.slice(cursor.offset, cursor.offset + RESTORE_CHUNK_SIZE);
      const policyValues: Array<typeof schema.policy.$inferInsert> = [];
      const configurationValues: Array<typeof schema.configuration.$inferInsert> = [];
      const deploymentValues: Array<typeof schema.policyDeployment.$inferInsert> = [];

      for (const policy of slice) {
        const policyId = ids.policies.get(policy.key)!;

        policyValues.push({
          id: policyId,
          organizationId,
          name: policy.name,
          notes: policy.notes,
          enabled: policy.enabled ?? true,
          createdAt: timestamp,
          updatedAt: timestamp,
        });

        for (const [kind, data] of policy.configurations) {
          configurationValues.push({
            policyId,
            kind,
            scope: policy.configurationScopes[kind] ?? "device",
            data,
            hash: yield* hashJson(data),
          });
        }

        deploymentValues.push({
          id: restoreScopedId("dep_", seed, `deployment:${policy.key}`),
          organizationId,
          policyId,
          version: 1,
          snapshot: {
            ...Object.fromEntries(policy.configurations),
            ...(Object.keys(policy.configurationScopes).length > 0
              ? { [POLICY_SNAPSHOT_SCOPES_KEY]: policy.configurationScopes }
              : {}),
            ...(policy.enabled === false ? { [POLICY_SNAPSHOT_ENABLED_KEY]: false } : {}),
          },
          createdByAccountId: context.actor.accountId,
          createdAt: timestamp,
        });
      }

      if (policyValues.length > 0) yield* tx.insert(schema.policy).ignore().values(policyValues);

      if (configurationValues.length > 0)
        yield* tx.insert(schema.configuration).ignore().values(configurationValues);

      if (deploymentValues.length > 0)
        yield* tx.insert(schema.policyDeployment).ignore().values(deploymentValues);

      if (cursor.offset + slice.length >= bundle.policies.length)
        return finishPhase(cursor, slice.length);

      return advance(cursor, slice.length, { offset: cursor.offset + slice.length });
    }

    if (cursor.phase === "groups") {
      const slice = bundle.groups.slice(cursor.offset, cursor.offset + RESTORE_CHUNK_SIZE);
      const directoryGroups = yield* loadDirectoryGroupIds(tx, organizationId);
      const groupValues: Array<typeof schema.enterpriseGroup.$inferInsert> = [];
      const groupPolicyValues: Array<{ groupId: string; policyId: string }> = [];
      let skippedDirectoryLinks = 0;

      for (const group of slice) {
        const groupId = ids.groups.get(group.key)!;
        const dynamic = group.kind === "dynamic";
        const remapped = dynamic
          ? remapDynamicGroupRuleGroups(group.rules ?? null, (id) => ids.groups.get(id))
          : { rules: null, missing: [] as ReadonlyArray<string> };

        if (remapped.missing.length > 0)
          return yield* Effect.fail(
            new TenantRestoreError({
              reason: "invalid_bundle",
              message: `Group "${group.name}" references group ids that are not in this backup`,
            }),
          );

        const directoryGroupId =
          !dynamic && group.directoryGroupId && directoryGroups.has(group.directoryGroupId)
            ? group.directoryGroupId
            : null;

        if (group.directoryGroupId && !directoryGroupId) skippedDirectoryLinks++;

        groupValues.push({
          id: groupId,
          organizationId,
          name: group.name,
          notes: group.notes,
          kind: dynamic ? "dynamic" : "manual",
          rules: remapped.rules,
          directoryGroupId,
          createdAt: timestamp,
          updatedAt: timestamp,
        });

        for (const policyKey of group.policyKeys) {
          const policyId = ids.policies.get(policyKey);

          if (policyId) groupPolicyValues.push({ groupId, policyId });
        }
      }

      if (groupValues.length > 0)
        yield* tx.insert(schema.enterpriseGroup).ignore().values(groupValues);

      if (groupPolicyValues.length > 0)
        yield* tx.insert(schema.groupPolicy).ignore().values(groupPolicyValues);

      const delta = { skippedDirectoryLinks: cursor.skippedDirectoryLinks + skippedDirectoryLinks };

      if (cursor.offset + slice.length >= bundle.groups.length)
        return finishPhase(cursor, slice.length, delta);

      return advance(cursor, slice.length, { ...delta, offset: cursor.offset + slice.length });
    }

    if (cursor.phase === "directoryUsers") {
      const slice = bundle.directoryUsers.slice(cursor.offset, cursor.offset + RESTORE_CHUNK_SIZE);

      if (slice.length > 0)
        yield* tx
          .insert(schema.user)
          .ignore()
          .values(
            slice.map((user) => ({
              id: userIdFor(seed, user.email),
              organizationId,
              name: user.name,
              email: user.email,
              appleAccount: user.appleAccount ?? null,
              externalId: user.externalId,
              source: user.source,
              disabled: user.disabled,
              createdAt: timestamp,
              updatedAt: timestamp,
            })),
          );

      if (cursor.offset + slice.length >= bundle.directoryUsers.length)
        return finishPhase(cursor, slice.length);

      return advance(cursor, slice.length, { offset: cursor.offset + slice.length });
    }

    if (cursor.phase === "userAssignments") {
      const slice = bundle.userAssignments.slice(cursor.offset, cursor.offset + RESTORE_CHUNK_SIZE);
      const users = yield* loadUsersByEmail(tx, organizationId);
      const missing = new Map<string, { email: string; name: string }>();

      for (const assignment of slice) {
        if (!users.has(assignment.email))
          missing.set(assignment.email, { email: assignment.email, name: assignment.email });
      }

      if (missing.size > 0)
        yield* tx
          .insert(schema.user)
          .ignore()
          .values(
            [...missing.values()].map((user) => ({
              id: userIdFor(seed, user.email),
              organizationId,
              name: user.name,
              email: user.email,
              externalId: null,
              source: "manual" as const,
              disabled: false,
              createdAt: timestamp,
              updatedAt: timestamp,
            })),
          );

      const values: Array<{
        organizationId: string;
        userId: string;
        policyId: string;
        mode: "include" | "exclude";
        createdAt: Date;
      }> = [];

      for (const assignment of slice) {
        const userId = users.get(assignment.email) ?? userIdFor(seed, assignment.email);

        for (const policyKey of assignment.policyKeys) {
          const policyId = ids.policies.get(policyKey);

          if (policyId)
            values.push({
              organizationId,
              userId,
              policyId,
              mode: "include",
              createdAt: timestamp,
            });
        }

        for (const policyKey of assignment.excludedPolicyKeys) {
          const policyId = ids.policies.get(policyKey);

          if (policyId)
            values.push({
              organizationId,
              userId,
              policyId,
              mode: "exclude",
              createdAt: timestamp,
            });
        }
      }

      if (values.length > 0) yield* tx.insert(schema.userPolicy).ignore().values(values);

      if (cursor.offset + slice.length >= bundle.userAssignments.length)
        return finishPhase(cursor, slice.length);

      return advance(cursor, slice.length, { offset: cursor.offset + slice.length });
    }

    if (cursor.phase === "userGroupAssignments") {
      const slice = bundle.userGroupAssignments.slice(
        cursor.offset,
        cursor.offset + RESTORE_CHUNK_SIZE,
      );
      const groups = yield* loadDirectoryGroupIds(tx, organizationId);
      const values: Array<{
        organizationId: string;
        groupId: string;
        policyId: string;
        mode: "include" | "exclude";
        createdAt: Date;
      }> = [];

      for (const assignment of slice) {
        if (!groups.has(assignment.groupId)) continue;

        for (const policyKey of assignment.policyKeys) {
          const policyId = ids.policies.get(policyKey);

          if (policyId)
            values.push({
              organizationId,
              groupId: assignment.groupId,
              policyId,
              mode: "include",
              createdAt: timestamp,
            });
        }

        for (const policyKey of assignment.excludedPolicyKeys) {
          const policyId = ids.policies.get(policyKey);

          if (policyId)
            values.push({
              organizationId,
              groupId: assignment.groupId,
              policyId,
              mode: "exclude",
              createdAt: timestamp,
            });
        }
      }

      if (values.length > 0) yield* tx.insert(schema.userGroupPolicy).ignore().values(values);

      if (cursor.offset + slice.length >= bundle.userGroupAssignments.length)
        return finishPhase(cursor, slice.length);

      return advance(cursor, slice.length, { offset: cursor.offset + slice.length });
    }

    if (cursor.phase === "groupDevices") {
      const slice = bundle.groups.slice(cursor.offset, cursor.offset + RESTORE_CHUNK_SIZE);
      const devices = yield* loadDevices(tx, organizationId);
      const values: Array<{
        groupId: string;
        deviceId: string;
        source: "manual" | "dynamic" | "directory";
      }> = [];
      const seen = new Set<string>();
      let skippedDevices = 0;

      for (const group of slice) {
        const groupId = ids.groups.get(group.key)!;

        for (const device of group.devices ?? []) {
          const deviceId = resolveDevice(devices, device.key, device.serial);

          if (!deviceId) {
            skippedDevices++;
            continue;
          }

          const membership = `${groupId}:${deviceId}`;

          if (seen.has(membership)) continue;
          seen.add(membership);
          values.push({
            groupId,
            deviceId,
            source: group.kind === "dynamic" ? "dynamic" : (device.source ?? "manual"),
          });
        }
      }

      if (values.length > 0) yield* tx.insert(schema.groupDevice).ignore().values(values);

      const delta = {
        skippedDevices: cursor.skippedDevices + skippedDevices,
        restoredDevices: cursor.restoredDevices + values.length,
      };

      if (cursor.offset + slice.length >= bundle.groups.length)
        return finishPhase(cursor, slice.length, delta);

      return advance(cursor, slice.length, { ...delta, offset: cursor.offset + slice.length });
    }

    if (cursor.phase === "groupEdges") {
      const slice = bundle.groups.slice(cursor.offset, cursor.offset + RESTORE_CHUNK_SIZE);
      const values: Array<{ parentGroupId: string; childGroupId: string; createdAt: Date }> = [];

      for (const group of slice) {
        const parentGroupId = ids.groups.get(group.key);

        if (!parentGroupId) continue;

        for (const childKey of group.childGroupKeys ?? []) {
          const childGroupId = ids.groups.get(childKey);

          if (!childGroupId || childGroupId === parentGroupId) continue;
          values.push({ parentGroupId, childGroupId, createdAt: timestamp });
        }
      }

      if (values.length > 0) yield* tx.insert(schema.groupGroup).ignore().values(values);

      if (cursor.offset + slice.length >= bundle.groups.length)
        return finishPhase(cursor, slice.length);

      return advance(cursor, slice.length, { offset: cursor.offset + slice.length });
    }

    if (cursor.phase === "groupExclusions") {
      const slice = bundle.groups.slice(cursor.offset, cursor.offset + RESTORE_CHUNK_SIZE);
      const devices = yield* loadDevices(tx, organizationId);
      const users = yield* loadUsersByEmail(tx, organizationId);
      const values: Array<{
        groupId: string;
        target: "device" | "user";
        targetId: string;
        createdAt: Date;
      }> = [];

      for (const group of slice) {
        const groupId = ids.groups.get(group.key);

        if (!groupId) continue;

        for (const deviceKey of group.excludedDeviceKeys ?? []) {
          const deviceId = resolveDevice(devices, deviceKey, null);

          if (deviceId)
            values.push({ groupId, target: "device", targetId: deviceId, createdAt: timestamp });
        }

        for (const email of group.excludedUserEmails ?? []) {
          const userId = users.get(email.toLowerCase());

          if (userId)
            values.push({ groupId, target: "user", targetId: userId, createdAt: timestamp });
        }
      }

      if (values.length > 0) yield* tx.insert(schema.groupExclusion).ignore().values(values);

      if (cursor.offset + slice.length >= bundle.groups.length)
        return finishPhase(cursor, slice.length);

      return advance(cursor, slice.length, { offset: cursor.offset + slice.length });
    }

    if (cursor.phase === "groupSync") {
      const slice = bundle.groups.slice(cursor.offset, cursor.offset + RESTORE_CHUNK_SIZE);

      for (const group of slice) {
        const groupId = ids.groups.get(group.key);

        if (groupId) yield* syncGroupInheritance(tx, organizationId, groupId);
      }

      const complete = cursor.offset + slice.length >= bundle.groups.length;

      if (complete) yield* syncDirectoryGroupsForTenant(tx, organizationId, { now: timestamp });

      if (complete) return finishPhase(cursor, slice.length);

      return advance(cursor, slice.length, { offset: cursor.offset + slice.length });
    }

    if (cursor.phase === "applications") {
      const slice = bundle.applications.slice(cursor.offset, cursor.offset + RESTORE_CHUNK_SIZE);
      const directoryGroups = yield* loadDirectoryGroupIds(tx, organizationId);
      const applicationValues: Array<typeof schema.application.$inferInsert> = [];
      const installerValues: Array<typeof schema.applicationInstaller.$inferInsert> = [];
      const applicationGroupValues: Array<{ groupId: string; applicationId: string }> = [];
      const userGroupApplicationValues: Array<{
        organizationId: string;
        groupId: string;
        applicationId: string;
        createdAt: Date;
      }> = [];
      let applicationsWithoutFiles = 0;

      for (const application of slice) {
        const applicationId = ids.applications.get(application.key)!;
        const primaryR2Key = isTenantApplicationObjectKey(organizationId, application.r2Key)
          ? application.r2Key
          : null;

        applicationValues.push({
          id: applicationId,
          organizationId,
          name: application.name,
          platform: application.platform,
          bundleId: application.bundleId,
          version: application.version,
          source: application.source,
          manifestUrl: application.manifestUrl,
          storeId: application.storeId,
          fileName: application.fileName,
          contentType: application.contentType,
          size: application.size,
          sha256: application.sha256,
          r2Key: primaryR2Key,
          notes: application.notes,
          selfServiceDescription: application.selfServiceDescription ?? null,
          catalogueTitleId: application.catalogueTitleId ?? null,
          catalogueMethodId: application.catalogueMethodId ?? null,
          catalogueTarget: application.catalogueTarget ?? null,
          catalogueKind: application.catalogueKind ?? null,
          removeOnUnassign: application.removeOnUnassign ?? false,
          createdAt: timestamp,
          updatedAt: timestamp,
        });

        const installerInputs = application.installers?.length
          ? application.installers
          : [
              {
                platform: application.platform,
                source: application.source,
                bundleId: application.bundleId,
                version: application.version,
                manifestUrl: application.manifestUrl,
                storeId: application.storeId,
                fileName: application.fileName,
                contentType: application.contentType,
                size: application.size,
                sha256: application.sha256,
                r2Key: application.r2Key,
                minOsVersion: null,
                requiredCapability: null,
                windowsKind: null,
                installCommand: null,
                uninstallCommand: null,
                installContext: null,
                detectionRules: null,
                dependencies: null,
                successReturnCodes: null,
                priority: 0,
                provisioningExpiresAt: null,
              },
            ];

        let missingObject = application.source === "upload" && primaryR2Key === null;

        installerInputs.forEach((installer, index) => {
          const installerR2Key = isTenantApplicationObjectKey(organizationId, installer.r2Key)
            ? installer.r2Key
            : null;

          if (installer.source === "upload" && installerR2Key === null) missingObject = true;

          installerValues.push({
            id: restoreScopedId(
              "in_",
              seed,
              `installer:${application.key}:${index}:${installer.platform}`,
            ),
            organizationId,
            applicationId,
            platform: installer.platform,
            source: installer.source,
            bundleId: installer.bundleId ?? null,
            version: installer.version ?? null,
            manifestUrl: installer.manifestUrl ?? null,
            storeId: installer.storeId ?? null,
            fileName: installer.fileName ?? null,
            contentType: installer.contentType ?? null,
            size: installer.size ?? null,
            sha256: installer.sha256 ?? null,
            r2Key: installerR2Key,
            minOsVersion: installer.minOsVersion ?? null,
            requiredCapability: installer.requiredCapability ?? null,
            windowsKind: installer.windowsKind ?? null,
            installCommand: installer.installCommand ?? null,
            uninstallCommand: installer.uninstallCommand ?? null,
            installContext: installer.installContext ?? null,
            detectionRules: installer.detectionRules ?? null,
            dependencies: installer.dependencies ?? null,
            successReturnCodes: installer.successReturnCodes ?? null,
            priority: installer.priority ?? 0,
            provisioningExpiresAt: installer.provisioningExpiresAt
              ? new Date(installer.provisioningExpiresAt)
              : null,
            createdAt: timestamp,
            updatedAt: timestamp,
          });
        });

        for (const groupKey of application.groupKeys) {
          const groupId = ids.groups.get(groupKey);

          if (groupId) applicationGroupValues.push({ groupId, applicationId });
        }

        for (const groupId of application.userGroupIds ?? [])
          if (directoryGroups.has(groupId))
            userGroupApplicationValues.push({
              organizationId,
              groupId,
              applicationId,
              createdAt: timestamp,
            });

        if (missingObject) applicationsWithoutFiles++;
      }

      if (applicationValues.length > 0)
        yield* tx.insert(schema.application).ignore().values(applicationValues);

      if (installerValues.length > 0)
        yield* tx.insert(schema.applicationInstaller).ignore().values(installerValues);

      if (applicationGroupValues.length > 0)
        yield* tx.insert(schema.applicationGroup).ignore().values(applicationGroupValues);

      if (userGroupApplicationValues.length > 0)
        yield* tx.insert(schema.userGroupApplication).ignore().values(userGroupApplicationValues);

      const delta = {
        applicationsWithoutFiles: cursor.applicationsWithoutFiles + applicationsWithoutFiles,
      };

      if (cursor.offset + slice.length >= bundle.applications.length)
        return finishPhase(cursor, slice.length, delta);

      return advance(cursor, slice.length, { ...delta, offset: cursor.offset + slice.length });
    }

    if (cursor.phase === "deviceAssignments") {
      const slice = bundle.deviceAssignments.slice(
        cursor.offset,
        cursor.offset + RESTORE_CHUNK_SIZE,
      );
      const devices = yield* loadDevices(tx, organizationId);
      const devicePolicyValues: Array<{
        deviceId: string;
        policyId: string;
        mode: "include" | "exclude";
      }> = [];
      const applicationDeviceValues: Array<{ deviceId: string; applicationId: string }> = [];
      let skippedDeviceAssignments = 0;

      for (const assignment of slice) {
        const deviceId = resolveDevice(devices, assignment.deviceKey, assignment.deviceSerial);

        if (!deviceId) {
          skippedDeviceAssignments++;
          continue;
        }

        for (const policyKey of assignment.policyKeys) {
          const policyId = ids.policies.get(policyKey);

          if (policyId) devicePolicyValues.push({ deviceId, policyId, mode: "include" });
        }

        for (const policyKey of assignment.excludedPolicyKeys) {
          const policyId = ids.policies.get(policyKey);

          if (policyId) devicePolicyValues.push({ deviceId, policyId, mode: "exclude" });
        }

        for (const applicationKey of assignment.applicationKeys) {
          const applicationId = ids.applications.get(applicationKey);

          if (applicationId) applicationDeviceValues.push({ deviceId, applicationId });
        }
      }

      if (devicePolicyValues.length > 0)
        yield* tx.insert(schema.devicePolicy).ignore().values(devicePolicyValues);

      if (applicationDeviceValues.length > 0)
        yield* tx.insert(schema.applicationDevice).ignore().values(applicationDeviceValues);

      const delta = {
        skippedDeviceAssignments: cursor.skippedDeviceAssignments + skippedDeviceAssignments,
        restoredDeviceAssignments:
          cursor.restoredDeviceAssignments +
          devicePolicyValues.length +
          applicationDeviceValues.length,
      };

      if (cursor.offset + slice.length >= bundle.deviceAssignments.length)
        return finishPhase(cursor, slice.length, delta);

      return advance(cursor, slice.length, { ...delta, offset: cursor.offset + slice.length });
    }

    if (cursor.phase === "preRegistrations") {
      const slice = bundle.preRegistrations.slice(
        cursor.offset,
        cursor.offset + RESTORE_CHUNK_SIZE,
      );
      const devices = yield* loadDevices(tx, organizationId);
      const values: Array<typeof schema.devicePreRegistration.$inferInsert> = [];

      for (const row of slice) {
        const consumedDeviceId = row.consumedDeviceKey
          ? resolveDevice(devices, row.consumedDeviceKey, null)
          : undefined;

        if (row.consumedDeviceKey && !consumedDeviceId) continue;

        values.push({
          id: restoreScopedId("pr_", seed, `preRegistration:${row.serial.toLowerCase()}`),
          organizationId,
          serial: row.serial,
          name: row.name,
          assetTag: row.assetTag,
          notes: row.notes,
          groupId: row.groupKey ? (ids.groups.get(row.groupKey) ?? null) : null,
          consumedDeviceId: consumedDeviceId ?? null,
          createdAt: timestamp,
          updatedAt: timestamp,
        });
      }

      if (values.length > 0) yield* tx.insert(schema.devicePreRegistration).ignore().values(values);

      if (cursor.offset + slice.length >= bundle.preRegistrations.length)
        return finishPhase(cursor, slice.length);

      return advance(cursor, slice.length, { offset: cursor.offset + slice.length });
    }

    if (cursor.phase === "enrollment") {
      if (bundle.enrollment) {
        const value = {
          code: bundle.enrollment.code,
          enabledApple: bundle.enrollment.enabledApple,
          enabledWindows: bundle.enrollment.enabledWindows,
          enabledAndroid: bundle.enrollment.enabledAndroid,
          enabledAssetTag: bundle.enrollment.enabledAssetTag,
          maxDevices: bundle.enrollment.maxDevices,
          updatedAt: timestamp,
        };
        const access = bundle.enrollment.enrollmentAccess;
        const directoryEnabled = bundle.enrollment.directoryEnrollmentEnabled;

        const updated = yield* tx
          .update(schema.enterpriseEnrollment)
          .set({
            ...value,
            // A legacy bundle predates the access policy. Updating an existing
            // tenant must leave its current policy untouched rather than
            // downgrading an authenticated tenant to the legacy open link.
            ...(access !== undefined ? { enrollmentAccess: access } : {}),
            ...(directoryEnabled !== undefined
              ? { directoryEnrollmentEnabled: directoryEnabled }
              : {}),
          })
          .where(eq(schema.enterpriseEnrollment.organizationId, organizationId));

        if (updated.affectedRows === 0)
          yield* tx.insert(schema.enterpriseEnrollment).values({
            id: restoreScopedId("en_", seed, "enrollment"),
            organizationId,
            ...value,
            // A new tenant created from a legacy bundle keeps the behaviour
            // that bundle was captured under.
            enrollmentAccess: access ?? "open",
            directoryEnrollmentEnabled: directoryEnabled ?? true,
            createdAt: timestamp,
          });
      }

      return finishPhase(cursor, 1);
    }

    if (cursor.phase === "branding") {
      yield* tx
        .update(schema.organization)
        .set({
          name: bundle.name,
          displayName: bundle.branding.displayName,
          logo: bundle.branding.logo,
          supportEmail: bundle.branding.supportEmail,
          brandColor: bundle.branding.brandColor,
          metadata: bundle.metadata,
          updatedAt: timestamp,
        })
        .where(eq(schema.organization.id, organizationId));

      return finishPhase(cursor, 1);
    }

    // finalize / done
    return { cursor: { ...cursor, phase: "done" }, done: true, processed: 0 };
  });

export type RestoreApplied = {
  readonly counts: {
    readonly groups: number;
    readonly policies: number;
    readonly applications: number;
    readonly preRegistrations: number;
    readonly devices: number;
    readonly deviceAssignments: number;
  };
  readonly skippedDevices: number;
  readonly skippedDeviceAssignments: number;
  readonly skippedDirectoryLinks: number;
  readonly applicationsWithoutFiles: number;
  readonly ids: {
    readonly groups: Map<string, string>;
    readonly policies: Map<string, string>;
    readonly applications: Map<string, string>;
  };
};

export const restoreApplied = (
  bundle: ParsedBundle,
  cursor: RestoreCursor,
  seed: string,
): RestoreApplied => {
  const ids = restoreIdsFor(bundle, seed);

  return {
    counts: {
      groups: bundle.groups.length,
      policies: bundle.policies.length,
      applications: bundle.applications.length,
      preRegistrations: bundle.preRegistrations.length,
      devices: cursor.restoredDevices,
      deviceAssignments: cursor.restoredDeviceAssignments,
    },
    skippedDevices: cursor.skippedDevices,
    skippedDeviceAssignments: cursor.skippedDeviceAssignments,
    skippedDirectoryLinks: cursor.skippedDirectoryLinks,
    applicationsWithoutFiles: cursor.applicationsWithoutFiles,
    ids: {
      groups: ids.groups,
      policies: ids.policies,
      applications: ids.applications,
    },
  };
};

/** Run every phase in the caller's transaction (synchronous restore/cutover). */
export const applyRestoreBundle = (
  tx: TenantRestoreTransaction,
  context: RestoreApplyContext,
  onStep?: (cursor: RestoreCursor) => Effect.Effect<void, unknown>,
): Effect.Effect<RestoreApplied, unknown> =>
  Effect.gen(function* () {
    let cursor = initialRestoreCursor();

    for (;;) {
      const step = yield* runRestoreStep(tx, context, cursor);
      cursor = step.cursor;

      if (onStep) yield* onStep(cursor);
      if (step.done) break;
    }

    return restoreApplied(context.bundle, cursor, context.seed);
  });

/** The new random-backup branch uses a fresh seed per synchronous restore. */
export const newRestoreSeed = () => newId();
