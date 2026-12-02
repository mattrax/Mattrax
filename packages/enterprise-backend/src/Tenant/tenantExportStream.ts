import { Effect, Option, Schema } from "effect";
import { and, asc, count, desc, eq, inArray } from "drizzle-orm";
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

/** Rows fetched per export page. Small enough for a Worker to serialise cheaply. */
export const EXPORT_PAGE_SIZE = 250;

/**
 * The ordered top-level properties of a bundle. The stream writer emits them
 * in this order; the reader returns items for one section at a time so a job
 * never holds the whole tenant in memory.
 */
export const EXPORT_SECTIONS = [
  "header",
  "members",
  "groups",
  "policies",
  "applications",
  "deviceAssignments",
  "directoryUsers",
  "userAssignments",
  "userGroupAssignments",
  "enrollment",
  "preRegistrations",
  "scepCertificates",
  "auditTruncated",
  "auditLog",
] as const;

export type ExportSection = (typeof EXPORT_SECTIONS)[number];

export type ExportPage = {
  readonly items: ReadonlyArray<unknown>;
  /** Offset of the next page, or null when this section is complete. */
  readonly next: number | null;
};

export type ExportOptions = {
  readonly includeAudit?: boolean;
};

const iso = (date: Date | number | null | undefined) => {
  if (date == null) return new Date(0).toISOString();

  return (date instanceof Date ? date : new Date(date)).toISOString();
};

const safeFilename = (value: string) =>
  value
    .toLowerCase()
    .replaceAll(/[^a-z0-9._-]+/g, "-")
    .replaceAll(/^-+|-+$/g, "")
    .slice(0, 64) || "tenant";

export const exportFilename = (organization: EnterpriseOrganization, now: Date): string =>
  `tenant-${safeFilename(organization.slug)}-${now.toISOString().slice(0, 10)}.json`;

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

export const exportProfile = (organization: EnterpriseOrganization): TenantExportProfile => ({
  name: organization.name,
  slug: organization.slug,
  logo: organization.logo ?? null,
  displayName: organization.displayName ?? null,
  supportEmail: organization.supportEmail ?? null,
  brandColor: organization.brandColor ?? null,
  metadata: exportMetadata(organization.metadata),
});

type Totals = {
  readonly members: number;
  readonly groups: number;
  readonly policies: number;
  readonly applications: number;
  readonly directoryUsers: number;
  readonly userGroupAssignments: number;
  readonly preRegistrations: number;
  readonly scepCertificates: number;
  readonly auditLog: number;
};

export type ExportTotals = Totals & { readonly total: number };

const countRows = (value: unknown): number =>
  Number((value as { value?: unknown }[])?.[0]?.value ?? 0);

/** Counts for the progress denominator. Only root rows, never joined payloads. */
export const exportTotals = (
  db: EnterpriseDb,
  organizationId: string,
  options: ExportOptions = {},
): Effect.Effect<ExportTotals, unknown> =>
  Effect.gen(function* () {
    const members = countRows(
      yield* db
        .select({ value: count() })
        .from(schema.member)
        .where(eq(schema.member.organizationId, organizationId)),
    );
    const groups = countRows(
      yield* db
        .select({ value: count() })
        .from(schema.enterpriseGroup)
        .where(eq(schema.enterpriseGroup.organizationId, organizationId)),
    );
    const policies = countRows(
      yield* db
        .select({ value: count() })
        .from(schema.policy)
        .where(eq(schema.policy.organizationId, organizationId)),
    );
    const applications = countRows(
      yield* db
        .select({ value: count() })
        .from(schema.application)
        .where(eq(schema.application.organizationId, organizationId)),
    );
    const directoryUsers = countRows(
      yield* db
        .select({ value: count() })
        .from(schema.user)
        .where(eq(schema.user.organizationId, organizationId)),
    );
    const userGroups = countRows(
      yield* db
        .select({ value: count() })
        .from(schema.userGroup)
        .where(eq(schema.userGroup.organizationId, organizationId)),
    );
    const preRegistrations = countRows(
      yield* db
        .select({ value: count() })
        .from(schema.devicePreRegistration)
        .where(eq(schema.devicePreRegistration.organizationId, organizationId)),
    );
    const scepCertificates = countRows(
      yield* db
        .select({ value: count() })
        .from(schema.scepIssuedCertificate)
        .where(eq(schema.scepIssuedCertificate.organizationId, organizationId)),
    );
    const auditLog = options.includeAudit
      ? Math.min(
          countRows(
            yield* db
              .select({ value: count() })
              .from(schema.auditLog)
              .where(eq(schema.auditLog.organizationId, organizationId)),
          ),
          TENANT_EXPORT_MAX_ROWS,
        )
      : 0;

    const totals: Totals = {
      members,
      groups,
      policies,
      applications,
      directoryUsers,
      userGroupAssignments: userGroups,
      preRegistrations,
      scepCertificates,
      auditLog,
    };

    return {
      ...totals,
      total:
        members +
        groups +
        policies +
        applications +
        directoryUsers +
        totals.userGroupAssignments +
        preRegistrations +
        scepCertificates +
        auditLog,
    };
  });

const pageOf = <T>(
  items: ReadonlyArray<T>,
  offset: number,
  rawRows: number,
  limit: number,
): ExportPage => ({
  items,
  // The next offset is driven by the raw rows read, never by the filtered
  // items. A page can legitimately yield fewer elements (or none) while more
  // source rows remain.
  next: rawRows < limit ? null : offset + rawRows,
});

const allIds = <T extends { id: string }>(rows: ReadonlyArray<T>): Set<string> =>
  new Set(rows.map((row) => row.id));

const allGroupIds = (db: EnterpriseDb, organizationId: string) =>
  Effect.gen(function* () {
    const rows = yield* db
      .select({ id: schema.enterpriseGroup.id })
      .from(schema.enterpriseGroup)
      .where(eq(schema.enterpriseGroup.organizationId, organizationId));

    return allIds(rows);
  });

const allPolicyIds = (db: EnterpriseDb, organizationId: string) =>
  Effect.gen(function* () {
    const rows = yield* db
      .select({ id: schema.policy.id })
      .from(schema.policy)
      .where(eq(schema.policy.organizationId, organizationId));

    return allIds(rows);
  });

const allApplicationIds = (db: EnterpriseDb, organizationId: string) =>
  Effect.gen(function* () {
    const rows = yield* db
      .select({ id: schema.application.id })
      .from(schema.application)
      .where(eq(schema.application.organizationId, organizationId));

    return allIds(rows);
  });

const allDeviceIds = (db: EnterpriseDb, organizationId: string) =>
  Effect.gen(function* () {
    const rows = yield* db
      .select({ id: schema.device.id })
      .from(schema.device)
      .where(eq(schema.device.organizationId, organizationId));

    return allIds(rows);
  });

const page = (limit: number) => Math.max(1, Math.min(limit, TENANT_EXPORT_MAX_ROWS));

/**
 * Read one bounded page of one bundle section.
 *
 * Every query is scoped to the page's root ids and capped by `limit`; shared
 * id sets (all groups, policies, applications, devices) are small scalars and
 * keep each page self-contained so it can be retried without earlier pages.
 */
export const readExportSectionPage = (
  db: EnterpriseDb,
  organization: EnterpriseOrganization,
  section: ExportSection,
  offset: number,
  options: ExportOptions = {},
  limit = EXPORT_PAGE_SIZE,
): Effect.Effect<ExportPage, unknown> =>
  Effect.gen(function* () {
    const organizationId = organization.id;
    const pageSize = page(limit);

    if (section === "header") {
      return {
        items: [exportProfile(organization)],
        next: null,
      } satisfies ExportPage;
    }

    if (section === "auditTruncated") {
      if (!options.includeAudit) return { items: [], next: null };

      const auditRows = countRows(
        yield* db
          .select({ value: count() })
          .from(schema.auditLog)
          .where(eq(schema.auditLog.organizationId, organizationId)),
      );

      return { items: [auditRows > TENANT_EXPORT_MAX_ROWS], next: null };
    }

    if (section === "members") {
      const rows = yield* db
        .select()
        .from(schema.member)
        .where(eq(schema.member.organizationId, organizationId))
        .orderBy(asc(schema.member.accountId))
        .limit(pageSize)
        .offset(offset);

      if (rows.length === 0) return { items: [], next: null };

      const accountIds = [...new Set(rows.map((row) => row.accountId))];
      const accounts = accountIds.length
        ? yield* db
            .select({
              id: schema.account.id,
              name: schema.account.name,
              email: schema.account.email,
            })
            .from(schema.account)
            .where(inArray(schema.account.id, accountIds))
        : [];
      const byId = new Map(accounts.map((account) => [account.id, account]));

      const items: TenantExportMember[] = rows.flatMap((member) => {
        const account = byId.get(member.accountId);

        if (!account) return [];

        return [
          {
            email: account.email,
            name: account.name,
            role: member.role,
            createdAt: iso(member.createdAt),
          },
        ];
      });

      return pageOf(items, offset, rows.length, pageSize);
    }

    if (section === "groups") {
      const rows = yield* db
        .select()
        .from(schema.enterpriseGroup)
        .where(eq(schema.enterpriseGroup.organizationId, organizationId))
        .orderBy(asc(schema.enterpriseGroup.id))
        .limit(pageSize)
        .offset(offset);

      if (rows.length === 0) return { items: [], next: null };

      const ids = rows.map((row) => row.id);
      const groupIds = yield* allGroupIds(db, organizationId);
      const policyIds = yield* allPolicyIds(db, organizationId);

      const memberships = yield* db
        .select()
        .from(schema.groupDevice)
        .where(inArray(schema.groupDevice.groupId, ids));
      const children = yield* db
        .select()
        .from(schema.groupGroup)
        .where(inArray(schema.groupGroup.parentGroupId, ids));
      const exclusions = yield* db
        .select()
        .from(schema.groupExclusion)
        .where(inArray(schema.groupExclusion.groupId, ids));
      const policies = yield* db
        .select()
        .from(schema.groupPolicy)
        .where(inArray(schema.groupPolicy.groupId, ids));

      const deviceIds = [
        ...new Set(
          memberships.flatMap((link) => (link.source === "nested" ? [] : [link.deviceId])),
        ),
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
      const deviceById = new Map(devices.map((device) => [device.id, device]));

      const excludedUserIds = [
        ...new Set(exclusions.flatMap((row) => (row.target === "user" ? [row.targetId] : []))),
      ];
      const excludedUsers = excludedUserIds.length
        ? yield* db
            .select({ id: schema.user.id, email: schema.user.email })
            .from(schema.user)
            .where(inArray(schema.user.id, excludedUserIds))
        : [];
      const userById = new Map(excludedUsers.map((user) => [user.id, user]));

      const items: TenantExportGroup[] = rows.map((group) => ({
        key: group.id,
        name: group.name,
        notes: group.notes,
        kind: group.kind,
        rules: group.rules ?? null,
        directoryGroupId: group.directoryGroupId ?? null,
        devices: memberships.flatMap((link) => {
          if (link.groupId !== group.id || link.source === "nested") return [];
          const device = deviceById.get(link.deviceId);

          return device
            ? [{ key: device.id, name: device.name, serial: device.serial, source: link.source }]
            : [];
        }),
        childGroupKeys: children
          .filter((edge) => edge.parentGroupId === group.id && groupIds.has(edge.childGroupId))
          .map((edge) => edge.childGroupId),
        excludedDeviceKeys: exclusions.flatMap((row) => {
          if (row.groupId !== group.id || row.target !== "device") return [];

          return deviceById.has(row.targetId) ? [row.targetId] : [];
        }),
        excludedUserEmails: exclusions.flatMap((row) => {
          if (row.groupId !== group.id || row.target !== "user") return [];
          const user = userById.get(row.targetId);

          return user ? [user.email] : [];
        }),
        policyKeys: policies
          .filter((link) => link.groupId === group.id && policyIds.has(link.policyId))
          .map((link) => link.policyId),
      }));

      return pageOf(items, offset, rows.length, pageSize);
    }

    if (section === "policies") {
      const rows = yield* db
        .select()
        .from(schema.policy)
        .where(eq(schema.policy.organizationId, organizationId))
        .orderBy(asc(schema.policy.id))
        .limit(pageSize)
        .offset(offset);

      if (rows.length === 0) return { items: [], next: null };

      const ids = rows.map((row) => row.id);
      const configurations = yield* db
        .select()
        .from(schema.configuration)
        .where(inArray(schema.configuration.policyId, ids));

      const byPolicy = new Map<
        string,
        { data: Record<string, Schema.Json>; scopes: Record<string, "device" | "user"> }
      >();

      for (const configuration of configurations) {
        const current = byPolicy.get(configuration.policyId) ?? { data: {}, scopes: {} };
        current.data[configuration.kind] = Schema.decodeUnknownSync(Schema.Json)(
          configuration.data,
        );

        if (configuration.scope === "user") current.scopes[configuration.kind] = "user";
        byPolicy.set(configuration.policyId, current);
      }

      const items: TenantExportPolicy[] = rows.map((policy) => {
        const configuration = byPolicy.get(policy.id);

        return {
          key: policy.id,
          name: policy.name,
          notes: policy.notes,
          ...(policy.enabled === false ? { enabled: false } : {}),
          configurations: configuration?.data ?? {},
          ...(configuration && Object.keys(configuration.scopes).length > 0
            ? { configurationScopes: configuration.scopes }
            : {}),
        };
      });

      return pageOf(items, offset, rows.length, pageSize);
    }

    if (section === "applications") {
      const rows = yield* db
        .select()
        .from(schema.application)
        .where(eq(schema.application.organizationId, organizationId))
        .orderBy(asc(schema.application.id))
        .limit(pageSize)
        .offset(offset);

      if (rows.length === 0) return { items: [], next: null };

      const ids = rows.map((row) => row.id);
      const groupIds = yield* allGroupIds(db, organizationId);
      const installers = yield* db
        .select()
        .from(schema.applicationInstaller)
        .where(inArray(schema.applicationInstaller.applicationId, ids));
      const groupLinks = yield* db
        .select()
        .from(schema.applicationGroup)
        .where(inArray(schema.applicationGroup.applicationId, ids));
      const userGroupLinks = yield* db
        .select()
        .from(schema.userGroupApplication)
        .where(inArray(schema.userGroupApplication.applicationId, ids));

      const installersByApplication = new Map<string, typeof installers>();

      for (const installer of installers) {
        installersByApplication.set(installer.applicationId, [
          ...(installersByApplication.get(installer.applicationId) ?? []),
          installer,
        ]);
      }

      const items: TenantExportApplication[] = rows.map((application) => ({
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
        selfServiceDescription: application.selfServiceDescription,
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
          windowsKind: installer.windowsKind,
          installCommand: installer.installCommand,
          uninstallCommand: installer.uninstallCommand,
          installContext: installer.installContext,
          detectionRules: installer.detectionRules,
          dependencies: installer.dependencies,
          successReturnCodes: installer.successReturnCodes,
          priority: installer.priority,
          provisioningExpiresAt: installer.provisioningExpiresAt
            ? iso(installer.provisioningExpiresAt)
            : null,
        })),
        groupKeys: groupLinks
          .filter((link) => link.applicationId === application.id && groupIds.has(link.groupId))
          .map((link) => link.groupId),
        userGroupIds: userGroupLinks
          .filter((link) => link.applicationId === application.id)
          .map((link) => link.groupId),
      }));

      return pageOf(items, offset, rows.length, pageSize);
    }

    if (section === "deviceAssignments") {
      const devices = yield* db
        .select({ id: schema.device.id, serial: schema.device.serial })
        .from(schema.device)
        .where(eq(schema.device.organizationId, organizationId))
        .orderBy(asc(schema.device.id))
        .limit(pageSize)
        .offset(offset);

      if (devices.length === 0) return { items: [], next: null };

      const ids = devices.map((device) => device.id);
      const policyIds = yield* allPolicyIds(db, organizationId);
      const applicationIds = yield* allApplicationIds(db, organizationId);
      const policies = yield* db
        .select()
        .from(schema.devicePolicy)
        .where(inArray(schema.devicePolicy.deviceId, ids));
      const applications = yield* db
        .select()
        .from(schema.applicationDevice)
        .where(inArray(schema.applicationDevice.deviceId, ids));

      const items: TenantExportDeviceAssignment[] = devices.flatMap((device) => {
        const devicePolicies = policies.filter((link) => link.deviceId === device.id);
        const deviceApplications = applications.filter((link) => link.deviceId === device.id);

        if (devicePolicies.length === 0 && deviceApplications.length === 0) return [];

        return [
          {
            deviceKey: device.id,
            deviceSerial: device.serial,
            policyKeys: devicePolicies
              .filter((link) => link.mode !== "exclude" && policyIds.has(link.policyId))
              .map((link) => link.policyId)
              .sort(),
            excludedPolicyKeys: devicePolicies
              .filter((link) => link.mode === "exclude" && policyIds.has(link.policyId))
              .map((link) => link.policyId)
              .sort(),
            applicationKeys: deviceApplications
              .filter((link) => applicationIds.has(link.applicationId))
              .map((link) => link.applicationId)
              .sort(),
          },
        ];
      });

      return pageOf(items, offset, devices.length, pageSize);
    }

    if (section === "directoryUsers") {
      const rows = yield* db
        .select({
          id: schema.user.id,
          email: schema.user.email,
          name: schema.user.name,
          appleAccount: schema.user.appleAccount,
          externalId: schema.user.externalId,
          source: schema.user.source,
          disabled: schema.user.disabled,
        })
        .from(schema.user)
        .where(eq(schema.user.organizationId, organizationId))
        .orderBy(asc(schema.user.email), asc(schema.user.id))
        .limit(pageSize)
        .offset(offset);

      const items: TenantExportDirectoryUser[] = rows.map(
        ({ email, name, appleAccount, externalId, source, disabled }) => ({
          email,
          name,
          appleAccount,
          externalId,
          source,
          disabled,
        }),
      );

      return pageOf(items, offset, rows.length, pageSize);
    }

    if (section === "userAssignments") {
      const users = yield* db
        .select({ id: schema.user.id, email: schema.user.email })
        .from(schema.user)
        .where(eq(schema.user.organizationId, organizationId))
        .orderBy(asc(schema.user.id))
        .limit(pageSize)
        .offset(offset);

      if (users.length === 0) return { items: [], next: null };

      const ids = users.map((user) => user.id);
      const policies = yield* db
        .select()
        .from(schema.userPolicy)
        .where(inArray(schema.userPolicy.userId, ids));

      const items: TenantExportUserAssignment[] = users.flatMap((user) => {
        const rows = policies.filter((link) => link.userId === user.id);

        if (rows.length === 0) return [];

        return [
          {
            email: user.email,
            policyKeys: rows.filter((link) => link.mode !== "exclude").map((link) => link.policyId),
            excludedPolicyKeys: rows
              .filter((link) => link.mode === "exclude")
              .map((link) => link.policyId),
          },
        ];
      });

      return pageOf(items, offset, users.length, pageSize);
    }

    if (section === "userGroupAssignments") {
      const groups = yield* db
        .select({ id: schema.userGroup.id })
        .from(schema.userGroup)
        .where(eq(schema.userGroup.organizationId, organizationId))
        .orderBy(asc(schema.userGroup.id))
        .limit(pageSize)
        .offset(offset);

      if (groups.length === 0) return { items: [], next: null };

      const ids = groups.map((group) => group.id);
      const policies = yield* db
        .select()
        .from(schema.userGroupPolicy)
        .where(inArray(schema.userGroupPolicy.groupId, ids));

      const items: TenantExportUserGroupAssignment[] = groups.flatMap((group) => {
        const rows = policies.filter((link) => link.groupId === group.id);

        if (rows.length === 0) return [];

        return [
          {
            groupId: group.id as TenantExportUserGroupAssignment["groupId"],
            policyKeys: rows.filter((link) => link.mode !== "exclude").map((link) => link.policyId),
            excludedPolicyKeys: rows
              .filter((link) => link.mode === "exclude")
              .map((link) => link.policyId),
          },
        ];
      });

      return pageOf(items, offset, groups.length, pageSize);
    }

    if (section === "enrollment") {
      if (offset > 0) return { items: [], next: null };

      const enrollment = yield* db.query.enterpriseEnrollment.findFirst({
        where: { organizationId },
      });

      if (!enrollment) return { items: [], next: null };

      const item: TenantExportEnrollment = {
        code: enrollment.code,
        enrollmentAccess: enrollment.enrollmentAccess ?? "account",
        directoryEnrollmentEnabled: enrollment.directoryEnrollmentEnabled ?? true,
        enabledApple: enrollment.enabledApple ?? true,
        enabledWindows: enrollment.enabledWindows ?? true,
        enabledAndroid: enrollment.enabledAndroid ?? false,
        enabledAssetTag: enrollment.enabledAssetTag ?? false,
        maxDevices: enrollment.maxDevices ?? 100,
      };

      return { items: [item], next: null };
    }

    if (section === "preRegistrations") {
      const rows = yield* db
        .select()
        .from(schema.devicePreRegistration)
        .where(eq(schema.devicePreRegistration.organizationId, organizationId))
        .orderBy(asc(schema.devicePreRegistration.id))
        .limit(pageSize)
        .offset(offset);

      if (rows.length === 0) return { items: [], next: null };

      const groupIds = yield* allGroupIds(db, organizationId);
      const deviceIds = yield* allDeviceIds(db, organizationId);

      const items: TenantExportPreRegistration[] = rows.map((row) => ({
        serial: row.serial,
        name: row.name,
        assetTag: row.assetTag,
        notes: row.notes,
        groupKey: row.groupId && groupIds.has(row.groupId) ? row.groupId : null,
        consumedDeviceKey:
          row.consumedDeviceId && deviceIds.has(row.consumedDeviceId) ? row.consumedDeviceId : null,
      }));

      return pageOf(items, offset, rows.length, pageSize);
    }

    if (section === "scepCertificates") {
      const rows = yield* db
        .select()
        .from(schema.scepIssuedCertificate)
        .where(eq(schema.scepIssuedCertificate.organizationId, organizationId))
        .orderBy(asc(schema.scepIssuedCertificate.serial))
        .limit(pageSize)
        .offset(offset);

      if (rows.length === 0) return { items: [], next: null };

      const deviceIds = yield* allDeviceIds(db, organizationId);

      const items: TenantExportCertificate[] = rows.map((row) => ({
        serial: row.serial,
        enrollmentId: row.enrollmentId,
        deviceKey: row.deviceId && deviceIds.has(row.deviceId) ? row.deviceId : null,
        notAfter: iso(row.notAfter),
        revokedAt: row.revokedAt ? iso(row.revokedAt) : null,
        createdAt: iso(row.createdAt),
      }));

      return pageOf(items, offset, rows.length, pageSize);
    }

    if (section === "auditLog") {
      if (!options.includeAudit || offset >= TENANT_EXPORT_MAX_ROWS)
        return { items: [], next: null };

      const queryLimit = Math.min(pageSize, TENANT_EXPORT_MAX_ROWS - offset);
      const rows = yield* db
        .select()
        .from(schema.auditLog)
        .where(eq(schema.auditLog.organizationId, organizationId))
        .orderBy(desc(schema.auditLog.createdAt))
        .limit(queryLimit)
        .offset(offset);

      const items: TenantExportAuditEntry[] = rows.map((entry) => ({
        action: entry.action,
        targetType: entry.targetType,
        targetId: entry.targetId,
        actorEmail: entry.actorEmail,
        metadata: redactAuditObjectKeys(entry.metadata),
        createdAt: iso(entry.createdAt),
      }));

      return pageOf(items, offset, rows.length, queryLimit);
    }

    return { items: [], next: null };
  });

/** Property key each array section writes in the bundle. */
export const EXPORT_SECTION_KEYS: Record<
  Exclude<ExportSection, "header" | "auditTruncated">,
  string
> = {
  members: "members",
  groups: "groups",
  policies: "policies",
  applications: "applications",
  deviceAssignments: "deviceAssignments",
  directoryUsers: "directoryUsers",
  userAssignments: "userAssignments",
  userGroupAssignments: "userGroupAssignments",
  enrollment: "enrollment",
  preRegistrations: "preRegistrations",
  scepCertificates: "scepCertificates",
  auditLog: "auditLog",
};

export const exportBundleVersion = TENANT_EXPORT_VERSION;
