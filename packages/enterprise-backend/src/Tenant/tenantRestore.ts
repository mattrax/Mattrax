import {
  ApplicationId,
  AuditId,
  DeploymentId,
  EnrollmentId,
  GroupId,
  InstallerId,
  PolicyId,
  PreRegistrationId,
  UserId,
} from "@mattrax/crypto";
import { Data, Effect, Option, Schema } from "effect";
import { eq, inArray } from "drizzle-orm";
import {
  POLICY_SNAPSHOT_ENABLED_KEY,
  POLICY_SNAPSHOT_SCOPES_KEY,
  TENANT_EXPORT_MAX_ROWS,
  TENANT_EXPORT_VERSION,
  TENANT_IMPORT_MAX_BYTES,
  TenantImportRequest,
  isSupportedDynamicGroupRulesVersion,
  isTenantApplicationObjectKey,
  tenantApplicationObjectPrefix,
  remapDynamicGroupRuleGroups,
  validateTenantBranding,
} from "@mattrax/enterprise-domain";
import type { TenantExportGroup } from "@mattrax/enterprise-domain";
import { syncDirectoryGroupsForTenant, syncGroupInheritance } from "@mattrax/mdm-core";
import { validateConfiguration } from "@mattrax/mdm-apple";
import { R2, schema } from "@mattrax/enterprise-core";
import { loadTenantEscrowKey } from "../Device/fdeEscrow.ts";
import { chunk } from "../bounded.ts";
import { readTenantBackup, runTenantBackup } from "./backup.ts";
import type { BackupActionError, BackupActor } from "./backup.ts";
import type { EnterpriseDb, EnterpriseOrganization } from "../schema.ts";

/** Restore obeys the same bundle size limit as a fresh import. */
export const TENANT_RESTORE_MAX_BYTES = TENANT_IMPORT_MAX_BYTES;

/** Rows per INSERT so a large tenant does not exceed the placeholder limit. */
const RESTORE_INSERT_CHUNK_SIZE = 200;

// The guard lives in the domain package so the delivery sinks (including
// mdm-apple) can apply it without depending on this module.
export { isTenantApplicationObjectKey, tenantApplicationObjectPrefix };

const AUDIT_OBJECT_KEY_PROPERTIES = new Set(["r2Key", "objectKey", "backupKey"]);

/** Object-key shapes that must never be exposed through audit metadata. */
const AUDIT_OBJECT_KEY_VALUE = /^(?:a|p|backups|diagnostics|handover|handovers)\//;

type AuditJson = string | number | boolean | null | AuditJson[] | { [key: string]: AuditJson };

/**
 * Remove R2 object keys from audit metadata before it is stored or returned.
 * `audit.read` is separate from `backups.read` and application permissions, so
 * a key visible here would let a read-only role acquire another resource's
 * object path.
 */
export const redactAuditObjectKeys = (value: unknown, depth = 0): AuditJson => {
  if (depth > 20) return "[redacted]";

  if (Array.isArray(value)) return value.map((entry) => redactAuditObjectKeys(entry, depth + 1));

  if (
    value === null ||
    typeof value === "string" ||
    typeof value === "number" ||
    typeof value === "boolean"
  )
    return value;

  if (typeof value !== "object") return "[redacted]";

  const output: Record<string, AuditJson> = {};

  for (const [name, entry] of Object.entries(value)) {
    if (AUDIT_OBJECT_KEY_PROPERTIES.has(name)) {
      output[name] = "[redacted]";
      continue;
    }

    output[name] =
      name === "key" && typeof entry === "string" && AUDIT_OBJECT_KEY_VALUE.test(entry)
        ? "[redacted]"
        : redactAuditObjectKeys(entry, depth + 1);
  }

  return output;
};

export class TenantRestoreError extends Data.TaggedError("TenantRestoreError")<{
  readonly reason: "invalid_bundle" | "snapshot_failed" | "write_failed";
  readonly message: string;
}> {}

export type TenantRestoreResult = {
  readonly backupId: string;
  /** Pinned snapshot taken immediately before the restore, for rollback. */
  readonly preRestoreBackupId: string;
  readonly restoredAt: string;
  readonly counts: {
    readonly groups: number;
    readonly policies: number;
    readonly applications: number;
    readonly preRegistrations: number;
    /** Device group memberships re-linked to devices still in the tenant. */
    readonly devices: number;
    /** Device-level policy and application links restored. */
    readonly deviceAssignments: number;
  };
  readonly skipped: {
    readonly members: number;
    readonly devices: number;
    /** Device-level links whose device no longer exists in the tenant. */
    readonly deviceAssignments: number;
    /** Directory links that could not be re-established (missing group or dynamic). */
    readonly directoryLinks?: number;
    readonly certificates: number;
    readonly auditLog: number;
  };
  /** Uploaded applications whose object bytes could not be re-linked. */
  readonly applicationsWithoutFiles: number;
};

/**
 * A restore result without a stored backup id. Uploaded bundles have no row in
 * the backup history, so they report the same result minus {@link backupId}.
 */
export type TenantBundleRestoreResult = Omit<TenantRestoreResult, "backupId">;

type ParsedBundle = {
  name: string;
  branding: {
    displayName: string | null;
    logo: string | null;
    supportEmail: string | null;
    brandColor: string | null;
  };
  metadata: string | null;
  enrollment?: {
    code: string | null;
    enrollmentAccess?: "open" | "account" | "directory";
    directoryEnrollmentEnabled?: boolean;
    enabledApple?: boolean;
    enabledWindows?: boolean;
    enabledAndroid?: boolean;
    enabledAssetTag?: boolean;
    maxDevices?: number;
  };
  policies: ReadonlyArray<{
    key: string;
    name: string;
    notes: string | null;
    /** Absent means enabled, matching backups made before the flag existed. */
    enabled?: boolean;
    configurations: ReadonlyArray<readonly [string, Schema.Json]>;
    configurationScopes: Readonly<Record<string, "device" | "user">>;
  }>;
  groups: ReadonlyArray<TenantExportGroup>;
  applications: ReadonlyArray<{
    key: string;
    name: string;
    platform: "apple" | "win" | "android";
    bundleId: string | null;
    version: string | null;
    source: "manifest" | "store" | "upload";
    manifestUrl: string | null;
    storeId: string | null;
    fileName: string | null;
    contentType: string | null;
    size: number | null;
    sha256: string | null;
    r2Key: string | null;
    notes: string | null;
    catalogueTitleId?: string | null;
    catalogueMethodId?: string | null;
    catalogueTarget?: string | null;
    catalogueKind?: string | null;
    removeOnUnassign?: boolean | null;
    installers?: ReadonlyArray<{
      platform: "apple" | "win" | "android";
      source: "manifest" | "store" | "upload";
      bundleId: string | null;
      version: string | null;
      manifestUrl: string | null;
      storeId: string | null;
      fileName: string | null;
      contentType: string | null;
      size: number | null;
      sha256: string | null;
      r2Key: string | null;
      minOsVersion: string | null;
      requiredCapability: string | null;
      priority: number;
      provisioningExpiresAt?: string | null;
    }>;
    groupKeys: ReadonlyArray<string>;
    userGroupIds: ReadonlyArray<string>;
  }>;
  deviceAssignments: ReadonlyArray<{
    deviceKey: string;
    deviceSerial: string | null;
    policyKeys: ReadonlyArray<string>;
    excludedPolicyKeys: ReadonlyArray<string>;
    applicationKeys: ReadonlyArray<string>;
  }>;
  directoryUsers: ReadonlyArray<{
    email: string;
    name: string;
    externalId: string | null;
    source: "manual" | "entra" | "google" | "scim";
    disabled: boolean;
  }>;
  userAssignments: ReadonlyArray<{
    email: string;
    policyKeys: ReadonlyArray<string>;
    excludedPolicyKeys: ReadonlyArray<string>;
  }>;
  userGroupAssignments: ReadonlyArray<{
    groupId: string;
    policyKeys: ReadonlyArray<string>;
    excludedPolicyKeys: ReadonlyArray<string>;
  }>;
  preRegistrations: ReadonlyArray<{
    serial: string;
    name: string | null;
    assetTag: string | null;
    notes: string | null;
    groupKey: string | null;
    consumedDeviceKey: string | null;
  }>;
  members: number;
  certificates: number;
  auditLog: number;
};

const invalid = (message: string) => new TenantRestoreError({ reason: "invalid_bundle", message });

const text = (value: string | null | undefined, max: number): string | null => {
  const trimmed = value?.trim();

  if (!trimmed) return null;

  if (trimmed.length > max) throw invalid(`A value is longer than ${max} characters`);

  return trimmed;
};

/**
 * Decode and validate a bundle for an in-place restore. Unlike import, ids are
 * remapped but device group memberships are re-linked by the exported device
 * key (and serial fallback) because those devices still exist in this tenant.
 */
export const parseTenantRestoreBundle = (
  text_: string,
  options: { readonly escrowCertificateFingerprintSha256?: string | null } = {},
): Effect.Effect<ParsedBundle, TenantRestoreError, never> =>
  Effect.gen(function* () {
    if (new TextEncoder().encode(text_).byteLength > TENANT_RESTORE_MAX_BYTES)
      return yield* Effect.fail(
        invalid(
          `The backup is larger than the ${Math.floor(TENANT_RESTORE_MAX_BYTES / 1024 / 1024)} MB restore limit`,
        ),
      );

    const raw = yield* Effect.try({
      // SAFETY: JSON.parse returns the untyped JSON grammar; the schema
      // decode immediately below validates every field before use.
      try: (): Schema.Json => JSON.parse(text_) as Schema.Json,
      catch: () => invalid("The backup is not valid JSON"),
    });

    const bundle = yield* Schema.decodeUnknownEffect(TenantImportRequest)(raw).pipe(
      Effect.mapError((error) =>
        invalid(`The backup does not match the bundle format: ${error.message}`),
      ),
    );

    if (bundle.version !== TENANT_EXPORT_VERSION)
      return yield* Effect.fail(
        invalid(
          `Unsupported backup version ${String(bundle.version)}. This server restores version ${TENANT_EXPORT_VERSION}.`,
        ),
      );

    const profile = bundle.tenant;
    const name = text(profile.name, 255);

    if (!name) return yield* Effect.fail(invalid("The backup tenant name is required"));

    const brandingErrors = validateTenantBranding(profile);
    const brandingError = Object.values(brandingErrors)[0];

    if (brandingError) return yield* Effect.fail(invalid(brandingError));

    const metadata = profile.metadata ? JSON.stringify(profile.metadata) : null;

    if (metadata && metadata.length > 60_000)
      return yield* Effect.fail(
        invalid("The tenant metadata is too large (limit 60000 characters)"),
      );

    const groups = bundle.groups ?? [];
    const policies = bundle.policies ?? [];
    const applications = bundle.applications ?? [];
    const preRegistrations = bundle.preRegistrations ?? [];

    for (const [label, rows] of [
      ["groups", groups],
      ["policies", policies],
      ["applications", applications],
      ["pre-registrations", preRegistrations],
    ] as const) {
      if (rows.length > TENANT_EXPORT_MAX_ROWS)
        return yield* Effect.fail(
          invalid(`The backup contains too many ${label} (limit ${TENANT_EXPORT_MAX_ROWS})`),
        );
    }

    const groupKeys = new Set<string>();

    for (const group of groups) {
      const key = text(group.key, 255);

      if (!key) return yield* Effect.fail(invalid("Every group needs a key"));

      if (groupKeys.has(key)) return yield* Effect.fail(invalid(`Duplicate group key "${key}"`));
      groupKeys.add(key);

      if (!text(group.name, 255)) return yield* Effect.fail(invalid(`Group "${key}" needs a name`));

      if (!Array.isArray(group.policyKeys))
        return yield* Effect.fail(
          invalid(`Group "${group.name}" must list its policy assignments`),
        );

      if (group.kind === "dynamic") {
        if (group.directoryGroupId)
          return yield* Effect.fail(
            invalid(`Dynamic group "${group.name}" cannot also be linked to a directory group`),
          );

        if (!group.rules)
          return yield* Effect.fail(
            invalid(`Dynamic group "${group.name}" has no membership rules`),
          );

        if (!isSupportedDynamicGroupRulesVersion(group.rules.version))
          return yield* Effect.fail(
            invalid(
              `Dynamic group "${group.name}" uses an unsupported rules version (${group.rules.version})`,
            ),
          );
      }
    }

    const policyKeys = new Set<string>();
    const parsedPolicies: Array<ParsedBundle["policies"][number]> = [];

    for (const policy of policies) {
      const key = text(policy.key, 255);

      if (!key) return yield* Effect.fail(invalid("Every policy needs a key"));

      if (policyKeys.has(key)) return yield* Effect.fail(invalid(`Duplicate policy key "${key}"`));
      policyKeys.add(key);

      const policyName = text(policy.name, 255);

      if (!policyName) return yield* Effect.fail(invalid(`Policy "${key}" needs a name`));

      const configurations = policy.configurations ?? {};

      if (!Schema.is(Schema.JsonObject)(configurations))
        return yield* Effect.fail(invalid(`Policy "${policyName}" has invalid configuration data`));

      const entries: Array<readonly [string, Schema.Json]> = [];
      const scopes: Record<string, "device" | "user"> = {};

      for (const [kind, data] of Object.entries(configurations)) {
        if (data === null || data === undefined)
          return yield* Effect.fail(
            invalid(`Policy "${policyName}" has an empty "${kind}" configuration`),
          );

        const configuration = Option.getOrUndefined(Schema.decodeUnknownOption(Schema.Json)(data));

        if (configuration === undefined)
          return yield* Effect.fail(
            invalid(`Policy "${policyName}" has invalid configuration data`),
          );

        const scope = policy.configurationScopes?.[kind] ?? "device";

        yield* validateConfiguration(kind, configuration, {
          ...(options.escrowCertificateFingerprintSha256 === undefined
            ? {}
            : { escrowCertificateFingerprintSha256: options.escrowCertificateFingerprintSha256 }),
          scope,
        }).pipe(Effect.mapError((message) => invalid(`Policy "${policyName}": ${message}`)));
        entries.push([kind, configuration]);

        if (scope === "user") scopes[kind] = "user";
      }

      parsedPolicies.push({
        key,
        name: policyName,
        notes: text(policy.notes, 10_000),
        ...(policy.enabled === false ? { enabled: false } : {}),
        configurations: entries,
        configurationScopes: scopes,
      });
    }

    for (const group of groups)
      for (const policyKey of group.policyKeys)
        if (!policyKeys.has(policyKey))
          return yield* Effect.fail(
            invalid(
              `Group "${group.name}" references policy "${policyKey}", which is not in this backup`,
            ),
          );

    const applicationKeys = new Set<string>();

    for (const application of applications) {
      const key = text(application.key, 255);

      if (!key) return yield* Effect.fail(invalid("Every application needs a key"));

      if (applicationKeys.has(key))
        return yield* Effect.fail(invalid(`Duplicate application key "${key}"`));
      applicationKeys.add(key);

      const applicationName = text(application.name, 255);

      if (!applicationName) return yield* Effect.fail(invalid(`Application "${key}" needs a name`));

      if (
        application.platform === "apple" &&
        application.source === "manifest" &&
        !application.manifestUrl?.trim()
      )
        return yield* Effect.fail(
          invalid(`Apple manifest application "${applicationName}" requires a manifest URL`),
        );

      if (application.source === "store" && !Number.isSafeInteger(Number(application.storeId)))
        return yield* Effect.fail(
          invalid(`Application "${applicationName}" must have a whole-number store ID`),
        );

      for (const groupKey of application.groupKeys ?? [])
        if (!groupKeys.has(groupKey))
          return yield* Effect.fail(
            invalid(
              `Application "${applicationName}" references group "${groupKey}", which is not in this backup`,
            ),
          );
    }

    const deviceAssignments = bundle.deviceAssignments ?? [];

    if (deviceAssignments.length > TENANT_EXPORT_MAX_ROWS)
      return yield* Effect.fail(
        invalid(
          `The backup contains too many device assignments (limit ${TENANT_EXPORT_MAX_ROWS})`,
        ),
      );

    const assignmentDeviceKeys = new Set<string>();
    const parsedDeviceAssignments: Array<ParsedBundle["deviceAssignments"][number]> = [];

    for (const assignment of deviceAssignments) {
      const deviceKey = text(assignment.deviceKey, 255);

      if (!deviceKey)
        return yield* Effect.fail(invalid("Every device assignment needs a device key"));

      if (assignmentDeviceKeys.has(deviceKey))
        return yield* Effect.fail(invalid(`Duplicate device assignment "${deviceKey}"`));
      assignmentDeviceKeys.add(deviceKey);

      const excluded = new Set(assignment.excludedPolicyKeys);

      for (const policyKey of assignment.policyKeys) {
        if (!policyKeys.has(policyKey))
          return yield* Effect.fail(
            invalid(
              `Device assignment "${deviceKey}" references policy "${policyKey}", which is not in this backup`,
            ),
          );

        if (excluded.has(policyKey))
          return yield* Effect.fail(
            invalid(`Device assignment "${deviceKey}" includes and excludes policy "${policyKey}"`),
          );
      }

      for (const policyKey of assignment.excludedPolicyKeys)
        if (!policyKeys.has(policyKey))
          return yield* Effect.fail(
            invalid(
              `Device assignment "${deviceKey}" references policy "${policyKey}", which is not in this backup`,
            ),
          );

      for (const applicationKey of assignment.applicationKeys)
        if (!applicationKeys.has(applicationKey))
          return yield* Effect.fail(
            invalid(
              `Device assignment "${deviceKey}" references application "${applicationKey}", which is not in this backup`,
            ),
          );

      parsedDeviceAssignments.push({
        deviceKey,
        deviceSerial: text(assignment.deviceSerial, 255),
        policyKeys: [...new Set(assignment.policyKeys)],
        excludedPolicyKeys: [...new Set(assignment.excludedPolicyKeys)],
        applicationKeys: [...new Set(assignment.applicationKeys)],
      });
    }

    const parsedDirectoryUsers: Array<ParsedBundle["directoryUsers"][number]> = [];
    const parsedUserAssignments: Array<ParsedBundle["userAssignments"][number]> = [];
    const parsedUserGroupAssignments: Array<ParsedBundle["userGroupAssignments"][number]> = [];

    for (const row of bundle.directoryUsers ?? []) {
      const email = text(row.email, 320)?.toLowerCase();

      if (!email || !email.includes("@"))
        return yield* Effect.fail(invalid("Every directory user needs a valid email"));

      parsedDirectoryUsers.push({
        email,
        name: text(row.name, 255) ?? email,
        externalId: text(row.externalId, 255),
        source: row.source,
        disabled: row.disabled,
      });
    }

    const validPolicyLists = (
      label: string,
      included: ReadonlyArray<string>,
      excluded: ReadonlyArray<string>,
    ) =>
      Effect.gen(function* () {
        for (const policyKey of included) {
          if (!policyKeys.has(policyKey))
            return yield* Effect.fail(
              invalid(`${label} references policy "${policyKey}", which is not in this backup`),
            );

          if (excluded.includes(policyKey))
            return yield* Effect.fail(invalid(`${label} includes and excludes the same policy`));
        }

        for (const policyKey of excluded)
          if (!policyKeys.has(policyKey))
            return yield* Effect.fail(
              invalid(`${label} references policy "${policyKey}", which is not in this backup`),
            );
      });

    for (const assignment of bundle.userAssignments ?? []) {
      const email = text(assignment.email, 320)?.toLowerCase();

      if (!email || !email.includes("@"))
        return yield* Effect.fail(invalid("Every user assignment needs a valid email"));

      yield* validPolicyLists(
        `User assignment "${email}"`,
        assignment.policyKeys,
        assignment.excludedPolicyKeys,
      );

      parsedUserAssignments.push({
        email,
        policyKeys: [...new Set(assignment.policyKeys)],
        excludedPolicyKeys: [...new Set(assignment.excludedPolicyKeys)],
      });
    }

    for (const assignment of bundle.userGroupAssignments ?? []) {
      const groupId = text(assignment.groupId, 255);

      if (!groupId)
        return yield* Effect.fail(invalid("Every user-group assignment needs a group id"));

      yield* validPolicyLists(
        `User-group assignment "${groupId}"`,
        assignment.policyKeys,
        assignment.excludedPolicyKeys,
      );

      parsedUserGroupAssignments.push({
        groupId,
        policyKeys: [...new Set(assignment.policyKeys)],
        excludedPolicyKeys: [...new Set(assignment.excludedPolicyKeys)],
      });
    }

    const serials = new Set<string>();

    for (const row of preRegistrations) {
      const serial = text(row.serial, 255);

      if (!serial) return yield* Effect.fail(invalid("Every pre-registration needs a serial"));

      if (serials.has(serial.toLowerCase()))
        return yield* Effect.fail(invalid(`Duplicate pre-registration serial "${serial}"`));
      serials.add(serial.toLowerCase());

      if (row.groupKey && !groupKeys.has(row.groupKey))
        return yield* Effect.fail(
          invalid(
            `Pre-registration "${serial}" references group "${row.groupKey}", which is not in this backup`,
          ),
        );
    }

    const enrollment = bundle.enrollment;

    if (
      enrollment?.maxDevices !== undefined &&
      (!Number.isSafeInteger(enrollment.maxDevices) ||
        enrollment.maxDevices < 0 ||
        enrollment.maxDevices > 1_000_000)
    )
      return yield* Effect.fail(
        invalid("The enrollment device limit must be a whole number between 0 and 1000000"),
      );

    if (enrollment?.code != null && enrollment.code.length > 255)
      return yield* Effect.fail(invalid("The enrollment code must be 255 characters or fewer"));

    const parsed: ParsedBundle = {
      name,
      branding: {
        displayName: text(profile.displayName, 255),
        logo: text(profile.logo, 500_000),
        supportEmail: text(profile.supportEmail, 320),
        brandColor: text(profile.brandColor, 7),
      },
      metadata,
      policies: parsedPolicies,
      groups,
      applications: applications.map((application) => ({
        // SAFETY: the schema decode above guarantees these strings exist and
        // the validation loop rejected empty keys and names.
        key: text(application.key, 255)!,
        name: text(application.name, 255)!,
        platform: application.platform,
        bundleId: text(application.bundleId, 255),
        version: text(application.version, 255),
        source: application.source,
        manifestUrl: application.manifestUrl ?? null,
        storeId: text(application.storeId, 255),
        fileName: text(application.fileName, 255),
        contentType: text(application.contentType, 255),
        size: application.size ?? null,
        sha256: text(application.sha256, 255),
        r2Key: application.r2Key ?? null,
        notes: text(application.notes, 10_000),
        catalogueTitleId: text(application.catalogueTitleId, 255),
        catalogueMethodId: text(application.catalogueMethodId, 255),
        catalogueTarget: text(application.catalogueTarget, 32),
        catalogueKind: text(application.catalogueKind, 64),
        removeOnUnassign: application.removeOnUnassign ?? false,
        installers: application.installers?.map((installer) => ({
          platform: installer.platform,
          source: installer.source,
          bundleId: text(installer.bundleId, 255),
          version: text(installer.version, 255),
          manifestUrl: installer.manifestUrl ?? null,
          storeId: text(installer.storeId, 255),
          fileName: text(installer.fileName, 255),
          contentType: text(installer.contentType, 255),
          size: installer.size ?? null,
          sha256: text(installer.sha256, 255),
          r2Key: installer.r2Key ?? null,
          minOsVersion: text(installer.minOsVersion, 255),
          requiredCapability: text(installer.requiredCapability, 255),
          priority: installer.priority ?? 0,
          provisioningExpiresAt: installer.provisioningExpiresAt ?? null,
        })),
        groupKeys: application.groupKeys ?? [],
        userGroupIds: Array.isArray(application.userGroupIds)
          ? application.userGroupIds.filter((id): id is string => typeof id === "string")
          : [],
      })),
      preRegistrations: preRegistrations.map((row) => ({
        // SAFETY: the validation loop above rejected pre-registrations without
        // a usable serial.
        serial: text(row.serial, 255)!,
        name: text(row.name, 255),
        assetTag: text(row.assetTag, 255),
        notes: text(row.notes, 10_000),
        groupKey: row.groupKey ?? null,
        consumedDeviceKey: row.consumedDeviceKey ?? null,
      })),
      deviceAssignments: parsedDeviceAssignments,
      directoryUsers: parsedDirectoryUsers,
      userAssignments: parsedUserAssignments,
      userGroupAssignments: parsedUserGroupAssignments,
      members: bundle.members?.length ?? 0,
      certificates: bundle.scepCertificates?.length ?? 0,
      auditLog: bundle.auditLog?.length ?? 0,
    };

    if (enrollment)
      parsed.enrollment = {
        code: enrollment.code?.trim() || null,
        enrollmentAccess: enrollment.enrollmentAccess,
        directoryEnrollmentEnabled: enrollment.directoryEnrollmentEnabled,
        enabledApple: enrollment.enabledApple,
        enabledWindows: enrollment.enabledWindows,
        enabledAndroid: enrollment.enabledAndroid,
        enabledAssetTag: enrollment.enabledAssetTag,
        maxDevices: enrollment.maxDevices,
      };

    return parsed;
  }).pipe(
    // `text()` bounds string fields by throwing; turn only that validation
    // failure into a typed error so unexpected defects still surface.
    Effect.catchDefect((defect) =>
      defect instanceof TenantRestoreError ? Effect.fail(defect) : Effect.die(defect),
    ),
  );

const hashJson = (value: Schema.Json) =>
  Effect.promise(() =>
    crypto.subtle.digest("SHA-256", new TextEncoder().encode(JSON.stringify(value))),
  ).pipe(
    Effect.map((digest) =>
      Array.from(new Uint8Array(digest), (byte) => byte.toString(16).padStart(2, "0")).join(""),
    ),
  );

/**
 * Replace this tenant's configuration with a backup's, keeping members,
 * devices, certificates and audit history. The existing `policy`, group,
 * application and pre-registration rows are removed first, inside the same
 * transaction as the inserts, so a failure leaves the previous configuration
 * untouched.
 *
 * Device group membership is re-linked when the exported device key (or its
 * serial) still exists in the tenant, and direct device-level policy/application
 * assignments are restored the same way. Uploaded application objects are also
 * reused: they live under this tenant's `a/<tenant>/` prefix and were not
 * touched by the restore.
 */
/** The subset of the database surface a restore needs. */
export type TenantRestoreTransaction = Pick<
  EnterpriseDb,
  "select" | "insert" | "update" | "delete" | "query" | "transaction"
>;

export type TenantRestoreApplied = {
  counts: TenantRestoreResult["counts"];
  skippedDevices: number;
  /** Device-level assignment rows whose device no longer exists. */
  skippedDeviceAssignments: number;
  /** Directory links dropped because the directory group is gone or the group is dynamic. */
  skippedDirectoryLinks: number;
  applicationsWithoutFiles: number;
  /** Source key -> new internal id, for callers that reference created rows. */
  ids: {
    groups: Map<string, string>;
    policies: Map<string, string>;
    applications: Map<string, string>;
  };
};

/**
 * Apply a parsed bundle inside an existing transaction (or any db-like handle).
 *
 * Exported so a deployment cutover writes devices, members and the SCEP CA in
 * the same transaction as the configuration. Prefer {@link applyBundle} for an
 * in-place restore, which owns its transaction.
 */
export const applyTenantBundle = (
  tx: TenantRestoreTransaction,
  organization: EnterpriseOrganization,
  bundle: ParsedBundle,
  actor: BackupActor,
  timestamp: Date,
): Effect.Effect<TenantRestoreApplied, unknown, never> =>
  Effect.gen(function* () {
    const existingDevices = yield* tx
      .select({ id: schema.device.id, serial: schema.device.serial })
      .from(schema.device)
      .where(eq(schema.device.organizationId, organization.id));

    const deviceIds = new Set(existingDevices.map((device) => device.id));

    const serials = new Map(
      existingDevices.flatMap((device) =>
        device.serial ? [[device.serial.toLowerCase(), device.id] as const] : [],
      ),
    );

    /**
     * Resolve an exported device to a device that still exists. The stable id
     * is authoritative; the serial is the fallback for a bundle captured before
     * the device was re-enrolled (which mints a new id).
     */
    const resolveDevice = (key: string, serial: string | null | undefined) =>
      (deviceIds.has(key) ? key : undefined) ??
      (serial ? serials.get(serial.toLowerCase()) : undefined);

    const enrollment = yield* tx.query.enterpriseEnrollment.findFirst({
      where: { organizationId: organization.id },
    });

    const existingPolicies = yield* tx
      .select({ id: schema.policy.id })
      .from(schema.policy)
      .where(eq(schema.policy.organizationId, organization.id));

    const existingGroups = yield* tx
      .select({ id: schema.enterpriseGroup.id })
      .from(schema.enterpriseGroup)
      .where(eq(schema.enterpriseGroup.organizationId, organization.id));

    const existingDirectoryGroups = yield* tx
      .select({ id: schema.userGroup.id })
      .from(schema.userGroup)
      .where(eq(schema.userGroup.organizationId, organization.id));

    const existingDirectoryGroupIds = new Set(existingDirectoryGroups.map((row) => row.id));

    const existingApplications = yield* tx
      .select({ id: schema.application.id })
      .from(schema.application)
      .where(eq(schema.application.organizationId, organization.id));

    const policyIds = existingPolicies.map((row) => row.id);
    const groupIds = existingGroups.map((row) => row.id);
    const applicationIds = existingApplications.map((row) => row.id);

    const applied = yield* Effect.gen(function* () {
      // Children first. Production cascades these from the parent rows, but
      // deleting explicitly keeps the order visible and measurable in tests.
      yield* tx
        .delete(schema.devicePreRegistration)
        .where(eq(schema.devicePreRegistration.organizationId, organization.id));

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
        .where(eq(schema.application.organizationId, organization.id));
      yield* tx
        .delete(schema.enterpriseGroup)
        .where(eq(schema.enterpriseGroup.organizationId, organization.id));
      yield* tx.delete(schema.policy).where(eq(schema.policy.organizationId, organization.id));

      const policyIdByKey = new Map<string, string>();

      for (const policy of bundle.policies) policyIdByKey.set(policy.key, PolicyId.make());

      const policyValues: Array<typeof schema.policy.$inferInsert> = [];
      const configurationValues: Array<typeof schema.configuration.$inferInsert> = [];
      const deploymentValues: Array<typeof schema.policyDeployment.$inferInsert> = [];

      for (const policy of bundle.policies) {
        const policyId = policyIdByKey.get(policy.key)!;

        policyValues.push({
          id: policyId,
          organizationId: organization.id,
          name: policy.name,
          notes: policy.notes,
          enabled: policy.enabled ?? true,
          createdAt: timestamp,
          updatedAt: timestamp,
        });

        for (const [kind, data] of policy.configurations)
          configurationValues.push({
            policyId,
            kind,
            scope: policy.configurationScopes[kind] ?? "device",
            data,
            hash: yield* hashJson(data),
          });

        deploymentValues.push({
          id: DeploymentId.make(),
          organizationId: organization.id,
          policyId,
          version: 1,
          snapshot: {
            ...Object.fromEntries(policy.configurations),
            ...(Object.keys(policy.configurationScopes).length > 0
              ? { [POLICY_SNAPSHOT_SCOPES_KEY]: policy.configurationScopes }
              : {}),
            ...(policy.enabled === false ? { [POLICY_SNAPSHOT_ENABLED_KEY]: false } : {}),
          },
          createdByAccountId: actor.accountId,
          createdAt: timestamp,
        });
      }

      // Chunked bulk writes: a large restore no longer pays one statement per
      // row, while each statement stays under the placeholder limit.
      for (const batch of chunk(policyValues, RESTORE_INSERT_CHUNK_SIZE))
        yield* tx.insert(schema.policy).values(batch);

      for (const batch of chunk(configurationValues, RESTORE_INSERT_CHUNK_SIZE))
        yield* tx.insert(schema.configuration).values(batch);

      for (const batch of chunk(deploymentValues, RESTORE_INSERT_CHUNK_SIZE))
        yield* tx.insert(schema.policyDeployment).values(batch);

      const groupIdByKey = new Map<string, string>();
      let skippedDirectoryLinks = 0;

      // Ids are generated up front so a rule can reference a group that is
      // inserted later in the same backup.
      for (const group of bundle.groups) groupIdByKey.set(group.key, GroupId.make());

      const groupValues: Array<typeof schema.enterpriseGroup.$inferInsert> = [];

      for (const group of bundle.groups) {
        const groupId = groupIdByKey.get(group.key)!;

        const dynamic = group.kind === "dynamic";

        // Group ids are regenerated by the restore. A `group` criterion must
        // be rewritten to the new id, or it would point at the id from the
        // source tenant (and be reported as a missing reference forever).
        const remapped = dynamic
          ? remapDynamicGroupRuleGroups(group.rules ?? null, (id) => groupIdByKey.get(id))
          : { rules: null, missing: [] as ReadonlyArray<string> };

        if (remapped.missing.length > 0)
          return yield* Effect.fail(
            new TenantRestoreError({
              reason: "invalid_bundle",
              message: `Group "${group.name}" references group ids that are not in this backup (${remapped.missing.join(", ")}).`,
            }),
          );

        const directoryGroupId =
          !dynamic &&
          group.directoryGroupId &&
          existingDirectoryGroupIds.has(group.directoryGroupId)
            ? group.directoryGroupId
            : null;

        if (group.directoryGroupId && !directoryGroupId) skippedDirectoryLinks++;

        groupValues.push({
          id: groupId,
          organizationId: organization.id,
          name: text(group.name, 255)!,
          notes: text(group.notes, 10_000),
          kind: dynamic ? "dynamic" : "manual",
          rules: remapped.rules,
          // Restore is in-place: directory groups survive it, so re-link only
          // when the exported directory group still exists. An older bundle
          // has no link and restores an unlinked group; a dynamic group can
          // never carry one.
          directoryGroupId,
          createdAt: timestamp,
          updatedAt: timestamp,
        });
      }

      for (const batch of chunk(groupValues, RESTORE_INSERT_CHUNK_SIZE))
        yield* tx.insert(schema.enterpriseGroup).values(batch);

      const groupPolicyValues: Array<{ groupId: string; policyId: string }> = [];

      for (const group of bundle.groups) {
        const groupId = groupIdByKey.get(group.key)!;

        for (const policyKey of group.policyKeys) {
          const policyId = policyIdByKey.get(policyKey);

          if (policyId) groupPolicyValues.push({ groupId, policyId });
        }
      }

      for (const batch of chunk(groupPolicyValues, RESTORE_INSERT_CHUNK_SIZE))
        yield* tx.insert(schema.groupPolicy).ignore().values(batch);

      // Deleting and recreating policies cascades their user and user-group
      // assignments away. Restore directory users first, then re-link the
      // assignments by their stable email and the directory group id, which
      // the restore does not replace. Older bundles have no directoryUsers
      // array, so assignments still create the missing manual user.
      const existingDirectoryUsers = yield* tx
        .select({ id: schema.user.id, email: schema.user.email })
        .from(schema.user)
        .where(eq(schema.user.organizationId, organization.id));

      const userIdByEmail = new Map(
        existingDirectoryUsers.map((user) => [user.email.toLowerCase(), user.id]),
      );

      const directoryUsersToCreate = new Map<string, ParsedBundle["directoryUsers"][number]>();

      for (const user of bundle.directoryUsers) {
        if (!userIdByEmail.has(user.email)) directoryUsersToCreate.set(user.email, user);
      }

      for (const assignment of bundle.userAssignments) {
        if (!userIdByEmail.has(assignment.email) && !directoryUsersToCreate.has(assignment.email))
          directoryUsersToCreate.set(assignment.email, {
            email: assignment.email,
            name: assignment.email,
            externalId: null,
            source: "manual",
            disabled: false,
          });
      }

      const userValues: Array<typeof schema.user.$inferInsert> = [];

      for (const user of directoryUsersToCreate.values()) {
        const id = UserId.make();
        userValues.push({
          id,
          organizationId: organization.id,
          name: user.name,
          email: user.email,
          externalId: user.externalId,
          source: user.source,
          disabled: user.disabled,
          createdAt: timestamp,
          updatedAt: timestamp,
        });
        userIdByEmail.set(user.email, id);
      }

      for (const batch of chunk(userValues, RESTORE_INSERT_CHUNK_SIZE))
        yield* tx.insert(schema.user).values(batch);

      const userPolicyValues: Array<{
        organizationId: string;
        userId: string;
        policyId: string;
        mode: "include" | "exclude";
        createdAt: Date;
      }> = [];

      for (const assignment of bundle.userAssignments) {
        const userId = userIdByEmail.get(assignment.email);

        if (!userId) continue;

        for (const policyKey of assignment.policyKeys) {
          const policyId = policyIdByKey.get(policyKey);

          if (policyId)
            userPolicyValues.push({
              organizationId: organization.id,
              userId,
              policyId,
              mode: "include",
              createdAt: timestamp,
            });
        }

        for (const policyKey of assignment.excludedPolicyKeys) {
          const policyId = policyIdByKey.get(policyKey);

          if (policyId)
            userPolicyValues.push({
              organizationId: organization.id,
              userId,
              policyId,
              mode: "exclude",
              createdAt: timestamp,
            });
        }
      }

      for (const batch of chunk(userPolicyValues, RESTORE_INSERT_CHUNK_SIZE))
        yield* tx.insert(schema.userPolicy).ignore().values(batch);

      const directoryGroups = yield* tx
        .select({ id: schema.userGroup.id })
        .from(schema.userGroup)
        .where(eq(schema.userGroup.organizationId, organization.id));

      const directoryGroupIds = new Set(directoryGroups.map((group) => group.id));

      const userGroupPolicyValues: Array<{
        organizationId: string;
        groupId: string;
        policyId: string;
        mode: "include" | "exclude";
        createdAt: Date;
      }> = [];

      for (const assignment of bundle.userGroupAssignments) {
        if (!directoryGroupIds.has(assignment.groupId)) continue;

        for (const policyKey of assignment.policyKeys) {
          const policyId = policyIdByKey.get(policyKey);

          if (policyId)
            userGroupPolicyValues.push({
              organizationId: organization.id,
              groupId: assignment.groupId,
              policyId,
              mode: "include",
              createdAt: timestamp,
            });
        }

        for (const policyKey of assignment.excludedPolicyKeys) {
          const policyId = policyIdByKey.get(policyKey);

          if (policyId)
            userGroupPolicyValues.push({
              organizationId: organization.id,
              groupId: assignment.groupId,
              policyId,
              mode: "exclude",
              createdAt: timestamp,
            });
        }
      }

      for (const batch of chunk(userGroupPolicyValues, RESTORE_INSERT_CHUNK_SIZE))
        yield* tx.insert(schema.userGroupPolicy).ignore().values(batch);

      let skippedDevices = 0;

      const groupDeviceValues: Array<{
        groupId: string;
        deviceId: string;
        source: "manual" | "dynamic" | "directory";
      }> = [];

      const seenMemberships = new Set<string>();

      for (const group of bundle.groups) {
        const groupId = groupIdByKey.get(group.key)!;

        for (const device of group.devices ?? []) {
          const deviceId = resolveDevice(device.key, device.serial);

          if (!deviceId) {
            skippedDevices++;
            continue;
          }

          const membership = `${groupId}:${deviceId}`;

          if (seenMemberships.has(membership)) continue;
          seenMemberships.add(membership);
          groupDeviceValues.push({
            groupId,
            deviceId,
            source: group.kind === "dynamic" ? "dynamic" : (device.source ?? "manual"),
          });
        }
      }

      for (const batch of chunk(groupDeviceValues, RESTORE_INSERT_CHUNK_SIZE))
        yield* tx.insert(schema.groupDevice).ignore().values(batch);

      // Nested groups are restored from their child edges. Inherited rows
      // were not exported, so they are re-derived below instead of trusting a
      // stale snapshot of a parent's membership.
      const childEdgeValues: Array<{
        parentGroupId: string;
        childGroupId: string;
        createdAt: Date;
      }> = [];

      for (const group of bundle.groups) {
        const parentGroupId = groupIdByKey.get(group.key);

        if (!parentGroupId) continue;

        for (const childKey of group.childGroupKeys ?? []) {
          const childGroupId = groupIdByKey.get(childKey);

          if (!childGroupId || childGroupId === parentGroupId) continue;
          childEdgeValues.push({ parentGroupId, childGroupId, createdAt: timestamp });
        }
      }

      for (const batch of chunk(childEdgeValues, RESTORE_INSERT_CHUNK_SIZE))
        yield* tx.insert(schema.groupGroup).ignore().values(batch);

      const exclusionValues: Array<{
        groupId: string;
        target: "device" | "user";
        targetId: string;
        createdAt: Date;
      }> = [];

      for (const group of bundle.groups) {
        const groupId = groupIdByKey.get(group.key);

        if (!groupId) continue;

        for (const deviceKey of group.excludedDeviceKeys ?? []) {
          const deviceId = resolveDevice(deviceKey, null);

          if (deviceId)
            exclusionValues.push({
              groupId,
              target: "device",
              targetId: deviceId,
              createdAt: timestamp,
            });
        }

        for (const email of group.excludedUserEmails ?? []) {
          const userId = userIdByEmail.get(email.toLowerCase());

          if (userId)
            exclusionValues.push({
              groupId,
              target: "user",
              targetId: userId,
              createdAt: timestamp,
            });
        }
      }

      for (const batch of chunk(exclusionValues, RESTORE_INSERT_CHUNK_SIZE))
        yield* tx.insert(schema.groupExclusion).ignore().values(batch);

      // Every restored group needs its inherited rows materialised. Each
      // refresh also walks its ancestors, so a child processed last still
      // corrects a parent that read it early.
      for (const groupId of groupIdByKey.values())
        yield* syncGroupInheritance(tx, organization.id, groupId);

      // Directory-linked groups are restored from live directory membership,
      // not from the exported device list: an in-place restore keeps directory
      // groups and their memberships. This also sweeps derived rows whose link
      // disappeared while the bundle was taken.
      yield* syncDirectoryGroupsForTenant(tx, organization.id, {
        now: timestamp,
      });

      const applicationIdByKey = new Map<string, string>();
      let applicationsWithoutFiles = 0;

      const applicationValues: Array<typeof schema.application.$inferInsert> = [];
      const installerValues: Array<typeof schema.applicationInstaller.$inferInsert> = [];

      for (const application of bundle.applications) {
        const applicationId = ApplicationId.make();
        applicationIdByKey.set(application.key, applicationId);

        // A bundle can only reference objects this tenant owns. Restore and
        // cutover both pass through here, so a foreign key is never persisted:
        // the row is kept (so assignments survive) with the object reference
        // stripped and the file reported for re-upload.
        const primaryR2Key = isTenantApplicationObjectKey(organization.id, application.r2Key)
          ? application.r2Key
          : null;

        applicationValues.push({
          id: applicationId,
          organizationId: organization.id,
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
          // Same tenant, so the object under `a/<tenant>/` still exists. A key
          // under another prefix is dropped rather than trusted.
          r2Key: primaryR2Key,
          notes: application.notes,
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
                priority: 0,
              },
            ];

        // A primary upload with no object is also a file the operator must
        // supply again, not just a missing installer.
        let missingObject = application.source === "upload" && primaryR2Key === null;

        for (const installer of installerInputs) {
          const installerR2Key = isTenantApplicationObjectKey(organization.id, installer.r2Key)
            ? installer.r2Key
            : null;

          if (installer.source === "upload" && installerR2Key === null) missingObject = true;

          installerValues.push({
            id: InstallerId.make(),
            organizationId: organization.id,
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
            priority: installer.priority ?? 0,
            provisioningExpiresAt: installer.provisioningExpiresAt
              ? new Date(installer.provisioningExpiresAt)
              : null,
            createdAt: timestamp,
            updatedAt: timestamp,
          });
        }

        if (missingObject) applicationsWithoutFiles++;
      }

      for (const batch of chunk(applicationValues, RESTORE_INSERT_CHUNK_SIZE))
        yield* tx.insert(schema.application).values(batch);

      for (const batch of chunk(installerValues, RESTORE_INSERT_CHUNK_SIZE))
        yield* tx.insert(schema.applicationInstaller).values(batch);

      const applicationGroupValues: Array<{ groupId: string; applicationId: string }> = [];

      for (const application of bundle.applications) {
        const applicationId = applicationIdByKey.get(application.key)!;

        for (const groupKey of application.groupKeys) {
          const groupId = groupIdByKey.get(groupKey);

          if (groupId) applicationGroupValues.push({ groupId, applicationId });
        }
      }

      for (const batch of chunk(applicationGroupValues, RESTORE_INSERT_CHUNK_SIZE))
        yield* tx.insert(schema.applicationGroup).ignore().values(batch);

      const applicationUserGroupValues: Array<{
        organizationId: string;
        groupId: string;
        applicationId: string;
        createdAt: Date;
      }> = [];

      for (const application of bundle.applications) {
        const applicationId = applicationIdByKey.get(application.key)!;

        for (const groupId of application.userGroupIds ?? []) {
          // Directory groups are not part of a bundle. Re-link only when the
          // restore target already has that group; otherwise drop the
          // assignment rather than pointing at an id the tenant does not own.
          if (!existingDirectoryGroupIds.has(groupId)) continue;

          applicationUserGroupValues.push({
            organizationId: organization.id,
            groupId,
            applicationId,
            createdAt: timestamp,
          });
        }
      }

      for (const batch of chunk(applicationUserGroupValues, RESTORE_INSERT_CHUNK_SIZE))
        yield* tx.insert(schema.userGroupApplication).ignore().values(batch);

      // Device-level assignments are part of the configuration, not the
      // device: the device itself survives a restore. A bundle entry whose
      // device has since been deleted is skipped and reported rather than
      // failing the whole restore.
      let skippedDeviceAssignments = 0;

      const devicePolicyValues: Array<{
        deviceId: string;
        policyId: string;
        mode: "include" | "exclude";
      }> = [];

      const applicationDeviceValues: Array<{ deviceId: string; applicationId: string }> = [];

      for (const assignment of bundle.deviceAssignments) {
        const deviceId = resolveDevice(assignment.deviceKey, assignment.deviceSerial);

        if (!deviceId) {
          skippedDeviceAssignments++;
          continue;
        }

        for (const policyKey of assignment.policyKeys)
          // SAFETY: parseTenantRestoreBundle rejected unknown policy keys.
          devicePolicyValues.push({
            deviceId,
            policyId: policyIdByKey.get(policyKey)!,
            mode: "include",
          });

        for (const policyKey of assignment.excludedPolicyKeys)
          // SAFETY: parseTenantRestoreBundle rejected unknown policy keys.
          devicePolicyValues.push({
            deviceId,
            policyId: policyIdByKey.get(policyKey)!,
            mode: "exclude",
          });

        for (const applicationKey of assignment.applicationKeys)
          // SAFETY: parseTenantRestoreBundle rejected unknown application keys.
          applicationDeviceValues.push({
            deviceId,
            applicationId: applicationIdByKey.get(applicationKey)!,
          });
      }

      for (const batch of chunk(devicePolicyValues, RESTORE_INSERT_CHUNK_SIZE))
        yield* tx.insert(schema.devicePolicy).ignore().values(batch);

      for (const batch of chunk(applicationDeviceValues, RESTORE_INSERT_CHUNK_SIZE))
        yield* tx.insert(schema.applicationDevice).ignore().values(batch);

      const preRegistrationValues: Array<typeof schema.devicePreRegistration.$inferInsert> = [];

      for (const row of bundle.preRegistrations) {
        // A consumed serial must stay consumed. If its device is gone, drop
        // the row rather than reopening an enrollment that already happened.
        const consumedDeviceId = row.consumedDeviceKey
          ? resolveDevice(row.consumedDeviceKey, null)
          : undefined;

        if (row.consumedDeviceKey && !consumedDeviceId) continue;

        preRegistrationValues.push({
          id: PreRegistrationId.make(),
          organizationId: organization.id,
          serial: row.serial,
          name: row.name,
          assetTag: row.assetTag,
          notes: row.notes,
          groupId: row.groupKey ? (groupIdByKey.get(row.groupKey) ?? null) : null,
          consumedDeviceId: consumedDeviceId ?? null,
          createdAt: timestamp,
          updatedAt: timestamp,
        });
      }

      for (const batch of chunk(preRegistrationValues, RESTORE_INSERT_CHUNK_SIZE))
        yield* tx.insert(schema.devicePreRegistration).values(batch);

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

        if (enrollment)
          // A legacy bundle predates the access policy. Updating an existing
          // tenant must leave its current policy untouched rather than
          // downgrading an authenticated tenant to the legacy open link.
          yield* tx
            .update(schema.enterpriseEnrollment)
            .set({
              ...value,
              ...(access !== undefined ? { enrollmentAccess: access } : {}),
              ...(directoryEnabled !== undefined
                ? { directoryEnrollmentEnabled: directoryEnabled }
                : {}),
            })
            .where(eq(schema.enterpriseEnrollment.organizationId, organization.id));
        else
          yield* tx.insert(schema.enterpriseEnrollment).values({
            id: EnrollmentId.make(),
            organizationId: organization.id,
            ...value,
            // A new tenant created from a legacy bundle keeps the behaviour
            // that bundle was captured under.
            enrollmentAccess: access ?? "open",
            directoryEnrollmentEnabled: directoryEnabled ?? true,
            createdAt: timestamp,
          });
      }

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
        .where(eq(schema.organization.id, organization.id));

      return {
        counts: {
          groups: bundle.groups.length,
          policies: bundle.policies.length,
          applications: bundle.applications.length,
          preRegistrations: bundle.preRegistrations.length,
          devices: groupDeviceValues.length,
          deviceAssignments: devicePolicyValues.length + applicationDeviceValues.length,
        },
        skippedDevices,
        skippedDeviceAssignments,
        skippedDirectoryLinks,
        applicationsWithoutFiles,
        ids: {
          groups: groupIdByKey,
          policies: policyIdByKey,
          applications: applicationIdByKey,
        },
      };
    });

    return applied;
  });

/**
 * Restore one bundle in its own transaction. The cutover import calls
 * {@link applyTenantBundle} directly so it can compose a larger write.
 */
const applyBundle = (
  db: EnterpriseDb,
  organization: EnterpriseOrganization,
  bundle: ParsedBundle,
  actor: BackupActor,
  timestamp: Date,
) => db.transaction((tx) => applyTenantBundle(tx, organization, bundle, actor, timestamp));

type RestoreSource =
  | { readonly kind: "backup"; readonly backupId: string }
  | { readonly kind: "upload"; readonly exportedAt?: string };

/**
 * Parse a bundle with the target tenant's escrow key. Validation happens
 * before any approval request and before the pre-restore snapshot, so a
 * malformed or incompatible file cannot consume an approval or write anything.
 */
const parseBundleForTenant = (
  db: EnterpriseDb,
  organization: EnterpriseOrganization,
  text: string,
): Effect.Effect<ParsedBundle, TenantRestoreError, never> =>
  Effect.gen(function* () {
    // Restoring into the same tenant keeps its escrow key, so a policy that
    // escrows FileVault keys must validate against that key rather than the
    // "new tenant" null used by import.
    const escrowKey = yield* loadTenantEscrowKey(db, organization.id).pipe(
      Effect.catch(() => Effect.succeed(undefined)),
    );

    return yield* parseTenantRestoreBundle(text, {
      escrowCertificateFingerprintSha256: escrowKey?.certificateFingerprintSha256 ?? null,
    });
  });

/**
 * Validate an uploaded bundle for this tenant without writing anything. Used
 * before an approval is requested and by the restore preview.
 */
export const validateTenantRestoreBundle = (
  db: EnterpriseDb,
  organization: EnterpriseOrganization,
  bundle: TenantImportRequest,
): Effect.Effect<void, TenantRestoreError, never> =>
  Effect.asVoid(parseBundleForTenant(db, organization, JSON.stringify(bundle)));

/**
 * Restore one decoded bundle into its own tenant. A pinned snapshot is taken
 * first so the operator can restore the pre-restore state if the bundle turns
 * out to be the wrong one. The restore itself is a single transaction.
 */
const restoreTenantFromText = (
  db: EnterpriseDb,
  organization: EnterpriseOrganization,
  options: {
    readonly text: string;
    readonly source: RestoreSource;
    readonly actor: BackupActor;
    readonly now?: Date;
    /** The operator must retype the tenant slug; ids cannot be restored blind. */
    readonly confirm: string;
  },
): Effect.Effect<TenantBundleRestoreResult, BackupActionError | TenantRestoreError, R2> =>
  Effect.gen(function* () {
    if (options.confirm !== organization.slug)
      return yield* Effect.fail(invalid("Type the tenant slug to confirm this restore"));

    const bundle = yield* parseBundleForTenant(db, organization, options.text);

    const timestamp = options.now ?? new Date();

    const snapshot = yield* runTenantBackup(db, organization.id, "manual", {
      retention: "pinned",
      actor: options.actor,
      now: timestamp,
    }).pipe(
      Effect.mapError(
        (cause) =>
          new TenantRestoreError({
            reason: "snapshot_failed",
            message: `Could not take a pre-restore snapshot: ${String(
              cause instanceof Error ? cause.message : cause,
            ).slice(0, 500)}`,
          }),
      ),
    );

    if (snapshot.status !== "succeeded")
      return yield* Effect.fail(
        new TenantRestoreError({
          reason: "snapshot_failed",
          message: `Could not take a pre-restore snapshot: ${
            snapshot.error ?? "the backup run failed"
          }`,
        }),
      );

    const applied = yield* applyBundle(db, organization, bundle, options.actor, timestamp).pipe(
      Effect.mapError((cause) =>
        // Bundle validation inside the transaction keeps its specific reason
        // and message; anything else is an unexpected write failure.
        cause instanceof TenantRestoreError
          ? cause
          : new TenantRestoreError({
              reason: "write_failed",
              message: `Could not write the restored configuration: ${String(
                cause instanceof Error ? cause.message : cause,
              ).slice(0, 500)}`,
            }),
      ),
    );

    yield* Effect.gen(function* () {
      yield* db.insert(schema.auditLog).values({
        id: AuditId.make(),
        organizationId: organization.id,
        actorAccountId: options.actor.accountId,
        actorEmail: options.actor.email,
        action: "tenant.restored",
        targetType: "tenant",
        targetId: organization.id,
        metadata: {
          ...(options.source.kind === "backup"
            ? { backupId: options.source.backupId }
            : {
                source: "upload",
                exportedAt: options.source.exportedAt?.slice(0, 40) ?? null,
              }),
          preRestoreBackupId: snapshot.id,
          counts: applied.counts,
          skipped: {
            members: bundle.members,
            devices: applied.skippedDevices,
            deviceAssignments: applied.skippedDeviceAssignments,
            directoryLinks: applied.skippedDirectoryLinks,
            certificates: bundle.certificates,
            auditLog: bundle.auditLog,
          },
        },
        createdAt: timestamp,
      });
    }).pipe(
      Effect.mapError(
        (cause) =>
          new TenantRestoreError({
            reason: "write_failed",
            message: `The restore was applied but the audit entry failed: ${String(
              cause instanceof Error ? cause.message : cause,
            ).slice(0, 500)}`,
          }),
      ),
    );

    return {
      preRestoreBackupId: snapshot.id,
      restoredAt: timestamp.toISOString(),
      counts: applied.counts,
      skipped: {
        members: bundle.members,
        devices: applied.skippedDevices,
        deviceAssignments: applied.skippedDeviceAssignments,
        directoryLinks: applied.skippedDirectoryLinks,
        certificates: bundle.certificates,
        auditLog: bundle.auditLog,
      },
      applicationsWithoutFiles: applied.applicationsWithoutFiles,
    };
  });

/** Restore a stored backup run after re-reading its object. */
export const restoreTenantFromBackup = (
  db: EnterpriseDb,
  organization: EnterpriseOrganization,
  options: {
    readonly backupId: string;
    readonly actor: BackupActor;
    readonly now?: Date;
    /** The operator must retype the tenant slug; ids cannot be restored blind. */
    readonly confirm: string;
  },
): Effect.Effect<TenantRestoreResult, BackupActionError | TenantRestoreError, R2> =>
  Effect.gen(function* () {
    if (options.confirm !== organization.slug)
      return yield* Effect.fail(invalid("Type the tenant slug to confirm this restore"));

    const loaded = yield* readTenantBackup(db, organization.id, options.backupId);
    const restored = yield* restoreTenantFromText(db, organization, {
      text: loaded.text,
      source: { kind: "backup", backupId: options.backupId },
      actor: options.actor,
      ...(options.now === undefined ? {} : { now: options.now }),
      confirm: options.confirm,
    });

    return { backupId: options.backupId, ...restored };
  });

/**
 * Restore an uploaded bundle into this tenant. The file may be a downloaded
 * backup or a tenant export from another deployment, so the bundle parser
 * validates its version and shape before the snapshot or any write happens.
 */
export const restoreTenantFromUploadedBundle = (
  db: EnterpriseDb,
  organization: EnterpriseOrganization,
  options: {
    readonly bundle: TenantImportRequest;
    readonly actor: BackupActor;
    readonly now?: Date;
    /** The operator must retype the tenant slug; ids cannot be restored blind. */
    readonly confirm: string;
  },
): Effect.Effect<TenantBundleRestoreResult, BackupActionError | TenantRestoreError, R2> =>
  restoreTenantFromText(db, organization, {
    text: JSON.stringify(options.bundle),
    source: {
      kind: "upload",
      ...(options.bundle.exportedAt === undefined ? {} : { exportedAt: options.bundle.exportedAt }),
    },
    actor: options.actor,
    ...(options.now === undefined ? {} : { now: options.now }),
    confirm: options.confirm,
  });
