import { GroupId } from "@mattrax/crypto";
import { Effect, Option, Schema } from "effect";
import { and, asc, desc, eq, inArray } from "drizzle-orm";
import { schema } from "@mattrax/enterprise-core";
import {
  JsonRecord,
  TENANT_EXPORT_MAX_ROWS,
  TENANT_EXPORT_VERSION,
} from "@mattrax/enterprise-domain";
import type {
  TenantExportApplication,
  TenantExportAuditEntry,
  TenantExportCertificate,
  TenantExportDeviceAssignment,
  TenantExportDirectoryUser,
  TenantExportEnvelope,
  TenantExportEnrollment,
  TenantExportGroup,
  TenantExportMember,
  TenantExportPolicy,
  TenantExportPreRegistration,
  TenantExportProfile,
  TenantExportUserAssignment,
  TenantExportUserGroupAssignment,
} from "@mattrax/enterprise-domain";
import { redactAuditObjectKeys } from "./tenantRestore.ts";
import type { EnterpriseDb, EnterpriseOrganization } from "../schema.ts";

export type TenantExportBundle = {
  readonly body: string;
  readonly filename: string;
  readonly version: number;
  readonly counts: {
    readonly members: number;
    readonly groups: number;
    readonly policies: number;
    readonly applications: number;
    readonly preRegistrations: number;
    readonly certificates: number;
  };
  readonly bundle: TenantExportEnvelope;
};

const iso = (date: Date | number | null | undefined) => {
  if (date == null) return new Date(0).toISOString();

  return (date instanceof Date ? date : new Date(date)).toISOString();
};

/** Filesystem-safe tenant name for the download `Content-Disposition`. */
const safeFilename = (value: string) =>
  value
    .toLowerCase()
    .replaceAll(/[^a-z0-9._-]+/g, "-")
    .replaceAll(/^-+|-+$/g, "")
    .slice(0, 64) || "tenant";

/**
 * `organization.metadata` is stored as JSON text. A malformed historical value
 * must not make the rest of a bundle unexportable.
 */
const exportMetadata = (
  value: string | null | undefined,
): Schema.Schema.Type<typeof JsonRecord> | null => {
  if (!value) return null;

  try {
    return Option.getOrUndefined(Schema.decodeUnknownOption(JsonRecord)(JSON.parse(value))) ?? null;
  } catch {
    return null;
  }
};

/** Drizzle builders are yieldable, but `Effect.all` needs real Effects. */
const queryEffect = <A, E, R>(builder: Effect.Effect<A, E, R>): Effect.Effect<A, E, R> =>
  Effect.gen(function* () {
    return yield* builder;
  });

/** Run independent reads with bounded concurrency and keep the object keys. */
const readAll = <T extends Record<string, Effect.Effect<unknown, unknown, unknown>>>(
  reads: T,
) =>
  Effect.all(
    Object.fromEntries(
      Object.entries(reads).map(([key, value]) => [key, queryEffect(value)]),
    ) as { [K in keyof T]: T[K] },
    { concurrency: 6 },
  );

/**
 * Build the versioned tenant bundle shared by the download endpoint and the
 * scheduled/manual backup job. The shape is deliberately unchanged from the
 * original HTTP handler; `now` and `includeAudit` are the only knobs.
 */
export const buildTenantExport = (
  db: EnterpriseDb,
  organization: EnterpriseOrganization,
  options: { readonly includeAudit?: boolean; readonly now?: Date } = {},
): Effect.Effect<TenantExportBundle, unknown> =>
  Effect.gen(function* () {
    const organizationId = organization.id;

    // Independent reads run together in waves. The bundle shape is unchanged;
    // only the wall-clock cost for a large tenant changes.
    const {
      members,
      directoryUserRows,
      groups,
      policies,
      applications,
      enrollment,
      preRegistrations,
      certificates,
      auditRows,
    } = yield* readAll({
        members: db
          .select()
          .from(schema.member)
          .where(eq(schema.member.organizationId, organizationId)),
        directoryUserRows: db
          .select({
            id: schema.user.id,
            email: schema.user.email,
            name: schema.user.name,
            externalId: schema.user.externalId,
            source: schema.user.source,
            disabled: schema.user.disabled,
          })
          .from(schema.user)
          .where(eq(schema.user.organizationId, organizationId))
          .orderBy(asc(schema.user.email), asc(schema.user.id)),
        groups: db
          .select()
          .from(schema.enterpriseGroup)
          .where(eq(schema.enterpriseGroup.organizationId, organizationId)),
        policies: db
          .select()
          .from(schema.policy)
          .where(eq(schema.policy.organizationId, organizationId)),
        applications: db
          .select()
          .from(schema.application)
          .where(eq(schema.application.organizationId, organizationId)),
        enrollment: db.query.enterpriseEnrollment.findFirst({
          where: { organizationId },
        }),
        preRegistrations: db
          .select()
          .from(schema.devicePreRegistration)
          .where(eq(schema.devicePreRegistration.organizationId, organizationId)),
        certificates: db
          .select()
          .from(schema.scepIssuedCertificate)
          .where(eq(schema.scepIssuedCertificate.organizationId, organizationId)),
        auditRows: options.includeAudit
          ? db
              .select()
              .from(schema.auditLog)
              .where(eq(schema.auditLog.organizationId, organizationId))
              .orderBy(desc(schema.auditLog.createdAt))
              .limit(TENANT_EXPORT_MAX_ROWS + 1)
          : Effect.succeed<ReadonlyArray<typeof schema.auditLog.$inferSelect>>([]),
      });

    const userIds = [...new Set(members.map((member) => member.accountId))];
    const groupIds = groups.map((group) => group.id);
    const policyIds = policies.map((policy) => policy.id);
    const applicationIds = applications.map((application) => application.id);
    const applicationIdSet = new Set(applicationIds);

    const {
      users,
      userPolicyRows,
      userGroupPolicyRows,
      installers,
      groupDevices,
      groupChildren,
      groupExclusions,
      devicePolicies,
      applicationDevices,
      applicationUserGroups,
      groupPolicies,
      configurations,
      applicationGroups,
    } = yield* readAll({
        users: userIds.length
          ? db
              .select({
                id: schema.account.id,
                name: schema.account.name,
                email: schema.account.email,
              })
              .from(schema.account)
              .where(inArray(schema.account.id, userIds))
          : Effect.succeed([]),
        userPolicyRows: policyIds.length
          ? db
              .select()
              .from(schema.userPolicy)
              .where(
                and(
                  eq(schema.userPolicy.organizationId, organizationId),
                  inArray(schema.userPolicy.policyId, policyIds),
                ),
              )
          : Effect.succeed([]),
        userGroupPolicyRows: policyIds.length
          ? db
              .select()
              .from(schema.userGroupPolicy)
              .where(
                and(
                  eq(schema.userGroupPolicy.organizationId, organizationId),
                  inArray(schema.userGroupPolicy.policyId, policyIds),
                ),
              )
          : Effect.succeed([]),
        installers: applicationIds.length
          ? db
              .select()
              .from(schema.applicationInstaller)
              .where(inArray(schema.applicationInstaller.applicationId, applicationIds))
          : Effect.succeed([]),
        groupDevices: groupIds.length
          ? db
              .select()
              .from(schema.groupDevice)
              .where(inArray(schema.groupDevice.groupId, groupIds))
          : Effect.succeed([]),
        groupChildren: groupIds.length
          ? db
              .select()
              .from(schema.groupGroup)
              .where(inArray(schema.groupGroup.parentGroupId, groupIds))
          : Effect.succeed([]),
        groupExclusions: groupIds.length
          ? db
              .select()
              .from(schema.groupExclusion)
              .where(inArray(schema.groupExclusion.groupId, groupIds))
          : Effect.succeed([]),
        devicePolicies: policyIds.length
          ? db
              .select()
              .from(schema.devicePolicy)
              .where(inArray(schema.devicePolicy.policyId, policyIds))
          : Effect.succeed([]),
        applicationDevices: applicationIds.length
          ? db
              .select()
              .from(schema.applicationDevice)
              .where(inArray(schema.applicationDevice.applicationId, applicationIds))
          : Effect.succeed([]),
        applicationUserGroups: applicationIds.length
          ? db
              .select({
                applicationId: schema.userGroupApplication.applicationId,
                groupId: schema.userGroupApplication.groupId,
              })
              .from(schema.userGroupApplication)
              .where(
                and(
                  eq(schema.userGroupApplication.organizationId, organizationId),
                  inArray(schema.userGroupApplication.applicationId, applicationIds),
                ),
              )
          : Effect.succeed([]),
        groupPolicies: groupIds.length
          ? db
              .select()
              .from(schema.groupPolicy)
              .where(inArray(schema.groupPolicy.groupId, groupIds))
          : Effect.succeed([]),
        configurations: policyIds.length
          ? db
              .select()
              .from(schema.configuration)
              .where(inArray(schema.configuration.policyId, policyIds))
          : Effect.succeed([]),
        applicationGroups: applicationIds.length
          ? db
              .select()
              .from(schema.applicationGroup)
              .where(inArray(schema.applicationGroup.applicationId, applicationIds))
          : Effect.succeed([]),
      });

    const usersById = new Map(users.map((user) => [user.id, user]));

    const directoryUsers: TenantExportDirectoryUser[] = directoryUserRows.map(
      ({ email, name, externalId, source, disabled }) => ({
        email,
        name,
        externalId,
        source,
        disabled,
      }),
    );

    const directoryUsersById = new Map(
      directoryUserRows.map((user) => [user.id, { id: user.id, email: user.email }]),
    );

    const installersByApplication = new Map<string, typeof installers>();

    for (const installer of installers) {
      const current = installersByApplication.get(installer.applicationId) ?? [];

      current.push(installer);
      installersByApplication.set(installer.applicationId, current);
    }

    // Direct device assignments are not derived from group membership, so they
    // need their own reads. Their devices are exported too, so a restore can
    // re-link them (or fall back to the serial when ids changed).
    const deviceIds = [
      ...new Set([
        // Inherited rows are re-derived from the child edges on restore.
        ...groupDevices.filter((link) => link.source !== "nested").map((link) => link.deviceId),
        ...devicePolicies.map((link) => link.deviceId),
        ...applicationDevices.map((link) => link.deviceId),
        ...groupExclusions
          .filter((exclusion) => exclusion.target === "device")
          .map((exclusion) => exclusion.targetId),
      ]),
    ];

    const devices = deviceIds.length
      ? yield* db
          .select({
            id: schema.device.id,
            name: schema.device.name,
            serial: schema.device.serial,
          })
          .from(schema.device)
          .where(
            and(
              eq(schema.device.organizationId, organizationId),
              inArray(schema.device.id, deviceIds),
            ),
          )
      : [];

    const devicesById = new Map(devices.map((device) => [device.id, device]));

    const policyKeys = new Set(policyIds);
    const groupPolicyKeys = new Map<string, string[]>();

    for (const link of groupPolicies) {
      if (!policyKeys.has(link.policyId)) continue;
      groupPolicyKeys.set(link.groupId, [
        ...(groupPolicyKeys.get(link.groupId) ?? []),
        link.policyId,
      ]);
    }

    const policyConfigurations = new Map<string, Record<string, Schema.Json>>();
    const policyConfigurationScopes = new Map<string, Record<string, "device" | "user">>();

    for (const configuration of configurations) {
      const current = policyConfigurations.get(configuration.policyId) ?? {};
      current[configuration.kind] = Schema.decodeUnknownSync(Schema.Json)(configuration.data);
      policyConfigurations.set(configuration.policyId, current);

      if (configuration.scope === "user") {
        const scopes = policyConfigurationScopes.get(configuration.policyId) ?? {};
        scopes[configuration.kind] = "user";
        policyConfigurationScopes.set(configuration.policyId, scopes);
      }
    }

    const groupKeys = new Set(groupIds);
    const applicationGroupKeys = new Map<string, string[]>();

    for (const link of applicationGroups) {
      if (!groupKeys.has(link.groupId)) continue;
      applicationGroupKeys.set(link.applicationId, [
        ...(applicationGroupKeys.get(link.applicationId) ?? []),
        link.groupId,
      ]);
    }

    const applicationUserGroupIds = new Map<string, string[]>();

    for (const link of applicationUserGroups) {
      applicationUserGroupIds.set(link.applicationId, [
        ...(applicationUserGroupIds.get(link.applicationId) ?? []),
        link.groupId,
      ]);
    }

    const auditTruncated = options.includeAudit
      ? auditRows.length > TENANT_EXPORT_MAX_ROWS
      : undefined;
    const auditLog: TenantExportAuditEntry[] | undefined = options.includeAudit
      ? auditRows.slice(0, TENANT_EXPORT_MAX_ROWS).map((entry) => ({
          action: entry.action,
          targetType: entry.targetType,
          targetId: entry.targetId,
          actorEmail: entry.actorEmail,
          // The archive leaves the deployment, so strip object keys here even
          // though every read path already redacts them.
          metadata: redactAuditObjectKeys(entry.metadata),
          createdAt: iso(entry.createdAt),
        }))
      : undefined;


    const profile: TenantExportProfile = {
      name: organization.name,
      slug: organization.slug,
      logo: organization.logo ?? null,
      displayName: organization.displayName ?? null,
      supportEmail: organization.supportEmail ?? null,
      brandColor: organization.brandColor ?? null,
      metadata: exportMetadata(organization.metadata),
    };

    const exportedMembers: TenantExportMember[] = members.flatMap((member) => {
      const user = usersById.get(member.accountId);

      if (!user) return [];

      return [
        {
          email: user.email,
          name: user.name,
          role: member.role,
          createdAt: iso(member.createdAt),
        },
      ];
    });

    const exportedGroups: TenantExportGroup[] = groups.map((group) => ({
      key: group.id,
      name: group.name,
      notes: group.notes,
      kind: group.kind,
      rules: group.rules ?? null,
      directoryGroupId: group.directoryGroupId ?? null,
      devices: groupDevices.flatMap((link) => {
        if (link.groupId !== group.id || link.source === "nested") return [];
        const device = devicesById.get(link.deviceId);

        if (!device) return [];

        return [
          {
            key: device.id,
            name: device.name,
            serial: device.serial,
            source: link.source,
          },
        ];
      }),
      childGroupKeys: groupChildren
        .filter((edge) => edge.parentGroupId === group.id && groupIds.includes(edge.childGroupId))
        .map((edge) => edge.childGroupId),
      excludedDeviceKeys: groupExclusions.flatMap((exclusion) => {
        if (exclusion.groupId !== group.id || exclusion.target !== "device") return [];
        const device = devicesById.get(exclusion.targetId);

        return device ? [device.id] : [];
      }),
      excludedUserEmails: groupExclusions.flatMap((exclusion) => {
        if (exclusion.groupId !== group.id || exclusion.target !== "user") return [];
        const user = directoryUsersById.get(exclusion.targetId);

        return user ? [user.email] : [];
      }),
      policyKeys: groupPolicyKeys.get(group.id) ?? [],
    }));

    const userAssignments = new Map<
      string,
      { policyKeys: string[]; excludedPolicyKeys: string[] }
    >();

    for (const row of userPolicyRows) {
      const entry = userAssignments.get(row.userId) ?? {
        policyKeys: [],
        excludedPolicyKeys: [],
      };

      (row.mode === "exclude" ? entry.excludedPolicyKeys : entry.policyKeys).push(row.policyId);
      userAssignments.set(row.userId, entry);
    }

    const exportedUserAssignments: TenantExportUserAssignment[] = [];

    for (const [userId, entry] of userAssignments) {
      const user = directoryUsersById.get(userId);

      if (!user) continue;

      exportedUserAssignments.push({
        email: user.email,
        policyKeys: entry.policyKeys,
        excludedPolicyKeys: entry.excludedPolicyKeys,
      });
    }

    const userGroupAssignments = new Map<
      string,
      { policyKeys: string[]; excludedPolicyKeys: string[] }
    >();

    for (const row of userGroupPolicyRows) {
      const entry = userGroupAssignments.get(row.groupId) ?? {
        policyKeys: [],
        excludedPolicyKeys: [],
      };

      (row.mode === "exclude" ? entry.excludedPolicyKeys : entry.policyKeys).push(row.policyId);
      userGroupAssignments.set(row.groupId, entry);
    }

    const exportedUserGroupAssignments: TenantExportUserGroupAssignment[] = [
      ...userGroupAssignments,
    ].map(([groupId, entry]) => ({ groupId: GroupId.fromParam(groupId), ...entry }));

    const exportedPolicies: TenantExportPolicy[] = policies.map((policy) => ({
      key: policy.id,
      name: policy.name,
      notes: policy.notes,
      ...(policy.enabled === false ? { enabled: false } : {}),
      configurations: policyConfigurations.get(policy.id) ?? {},
      ...(policyConfigurationScopes.has(policy.id)
        ? { configurationScopes: policyConfigurationScopes.get(policy.id)! }
        : {}),
    }));

    const exportedApplications: TenantExportApplication[] = applications.map((application) => ({
      key: application.id,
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
      r2Key: application.r2Key,
      notes: application.notes,
      catalogueTitleId: application.catalogueTitleId,
      catalogueMethodId: application.catalogueMethodId,
      catalogueTarget: application.catalogueTarget,
      catalogueKind: application.catalogueKind,
      removeOnUnassign: application.removeOnUnassign,
      installers: (installersByApplication.get(application.id) ?? []).map((installer) => ({
        platform: installer.platform,
        source: installer.source,
        bundleId: installer.bundleId,
        version: installer.version,
        manifestUrl: installer.manifestUrl,
        storeId: installer.storeId,
        fileName: installer.fileName,
        contentType: installer.contentType,
        size: installer.size,
        sha256: installer.sha256,
        r2Key: installer.r2Key,
        minOsVersion: installer.minOsVersion,
        requiredCapability: installer.requiredCapability,
        priority: installer.priority,
        provisioningExpiresAt: installer.provisioningExpiresAt
          ? iso(installer.provisioningExpiresAt)
          : null,
      })),
      groupKeys: applicationGroupKeys.get(application.id) ?? [],
      userGroupIds: applicationUserGroupIds.get(application.id) ?? [],
    }));

    const assignments = new Map<
      string,
      { policyKeys: string[]; excludedPolicyKeys: string[]; applicationKeys: string[] }
    >();

    const targetFor = (deviceId: string) => {
      const current = assignments.get(deviceId);

      if (current) return current;
      const created = { policyKeys: [], excludedPolicyKeys: [], applicationKeys: [] };

      assignments.set(deviceId, created);

      return created;
    };

    for (const link of devicePolicies) {
      const device = devicesById.get(link.deviceId);

      if (!device || !policyKeys.has(link.policyId)) continue;
      const target = targetFor(device.id);

      if (link.mode === "exclude") target.excludedPolicyKeys.push(link.policyId);
      else target.policyKeys.push(link.policyId);
    }

    for (const link of applicationDevices) {
      if (!devicesById.has(link.deviceId) || !applicationIdSet.has(link.applicationId)) continue;
      targetFor(link.deviceId).applicationKeys.push(link.applicationId);
    }

    const exportedDeviceAssignments: TenantExportDeviceAssignment[] = [...assignments.keys()]
      .sort()
      .flatMap((deviceId) => {
        const device = devicesById.get(deviceId);
        const target = assignments.get(deviceId);

        if (!device || !target) return [];

        return [
          {
            deviceKey: device.id,
            deviceSerial: device.serial,
            policyKeys: target.policyKeys.sort(),
            excludedPolicyKeys: target.excludedPolicyKeys.sort(),
            applicationKeys: target.applicationKeys.sort(),
          },
        ];
      });

    const exportedEnrollment: TenantExportEnrollment | undefined = enrollment
      ? {
          code: enrollment.code,
          enabledApple: enrollment.enabledApple ?? true,
          enabledWindows: enrollment.enabledWindows ?? true,
          enabledAndroid: enrollment.enabledAndroid ?? false,
          enabledAssetTag: enrollment.enabledAssetTag ?? false,
          maxDevices: enrollment.maxDevices ?? 100,
        }
      : undefined;

    const exportedPreRegistrations: TenantExportPreRegistration[] = preRegistrations.map((row) => ({
      serial: row.serial,
      name: row.name,
      assetTag: row.assetTag,
      notes: row.notes,
      groupKey: row.groupId && groupKeys.has(row.groupId) ? row.groupId : null,
      consumedDeviceKey:
        row.consumedDeviceId && devicesById.has(row.consumedDeviceId) ? row.consumedDeviceId : null,
    }));

    const exportedCertificates: TenantExportCertificate[] = certificates.map((row) => ({
      serial: row.serial,
      enrollmentId: row.enrollmentId,
      deviceKey: row.deviceId && devicesById.has(row.deviceId) ? row.deviceId : null,
      notAfter: iso(row.notAfter),
      revokedAt: row.revokedAt ? iso(row.revokedAt) : null,
      createdAt: iso(row.createdAt),
    }));

    const exportedAt = options.now ?? new Date();

    const bundle: TenantExportEnvelope = {
      version: TENANT_EXPORT_VERSION,
      exportedAt: exportedAt.toISOString(),
      tenant: profile,
      members: exportedMembers,
      groups: exportedGroups,
      policies: exportedPolicies,
      applications: exportedApplications,
      deviceAssignments: exportedDeviceAssignments,
      directoryUsers,
      userAssignments: exportedUserAssignments,
      userGroupAssignments: exportedUserGroupAssignments,
      enrollment: exportedEnrollment,
      preRegistrations: exportedPreRegistrations,
      scepCertificates: exportedCertificates,
      auditLog,
      auditTruncated,
    };

    return {
      body: JSON.stringify(bundle, null, 2),
      filename: `tenant-${safeFilename(organization.slug)}-${exportedAt
        .toISOString()
        .slice(0, 10)}.json`,
      version: TENANT_EXPORT_VERSION,
      counts: {
        members: exportedMembers.length,
        groups: exportedGroups.length,
        policies: exportedPolicies.length,
        applications: exportedApplications.length,
        preRegistrations: exportedPreRegistrations.length,
        certificates: exportedCertificates.length,
      },
      bundle,
    };
  });
