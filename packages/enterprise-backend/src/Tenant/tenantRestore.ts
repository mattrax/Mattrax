import { AuditId } from "@mattrax/crypto";
import { Effect, Option, Schema } from "effect";
import { eq } from "drizzle-orm";
import { TenantRestoreError, invalidRestore } from "./restoreError.ts";
import {
  TENANT_EXPORT_MAX_ROWS,
  TENANT_EXPORT_VERSION,
  TENANT_IMPORT_MAX_BYTES,
  TenantImportRequest,
  isSupportedDynamicGroupRulesVersion,
  isTenantApplicationObjectKey,
  tenantApplicationObjectPrefix,
  validateTenantBranding,
} from "@mattrax/enterprise-domain";
import type { TenantExportGroup } from "@mattrax/enterprise-domain";
import { validateConfiguration } from "@mattrax/mdm-apple";
import { R2, schema } from "@mattrax/enterprise-core";
import { loadTenantEscrowKey } from "../Device/fdeEscrow.ts";
import { readTenantBackup, runTenantBackup } from "./backup.ts";
import type { BackupActionError, BackupActor } from "./backup.ts";
import {
  applyRestoreBundle,
  initialRestoreCursor,
  newRestoreSeed,
  restoreApplied,
  runRestoreStep,
} from "./tenantRestoreApply.ts";
import type { RestoreCursor } from "./tenantRestoreApply.ts";
import {
  assertNoActiveTenantTransfer,
  enqueueTenantJob,
  updateTenantJobStep,
  withTenantJobHeartbeat,
} from "./jobs.ts";
import type { TenantJobConflict, TenantJobRow } from "./jobs.ts";
import type { EnterpriseDb, EnterpriseOrganization } from "../schema.ts";

/** Restore obeys the same bundle size limit as a fresh import. */
export const TENANT_RESTORE_MAX_BYTES = TENANT_IMPORT_MAX_BYTES;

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

export type ParsedBundle = {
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
    selfServiceDescription?: string | null;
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
      windowsKind?: "msi" | "msix" | "appx" | "store" | "win32" | null;
      installCommand?: string | null;
      uninstallCommand?: string | null;
      installContext?: "system" | "user" | null;
      detectionRules?: ReadonlyArray<{
        type: "file" | "registry" | "msi";
        path?: string | null;
        key?: string | null;
        valueName?: string | null;
        productCode?: string | null;
        exists?: boolean | null;
        equals?: string | null;
        version?: string | null;
      }> | null;
      dependencies?: ReadonlyArray<string> | null;
      successReturnCodes?: ReadonlyArray<number> | null;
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
    appleAccount: string | null;
    externalId: string | null;
    source: "manual" | "entra" | "google" | "asm" | "scim";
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

const invalid = invalidRestore;

const text = (value: string | null | undefined, max: number): string | null => {
  const trimmed = value?.trim();

  if (!trimmed) return null;

  if (trimmed.length > max) throw invalid(`A value is longer than ${max} characters`);

  return trimmed;
};

const WINDOWS_KINDS = new Set(["msi", "msix", "appx", "store", "win32"]);

const GUID = /^\{?[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}\}?$/i;

/** A restored installer must not carry a kind, rule or code the agent refuses. */
type RawDetectionRule = {
  type?: string | null;
  path?: string | null;
  version?: string | null;
  key?: string | null;
  valueName?: string | null;
  equals?: string | null;
  productCode?: string | null;
  exists?: boolean | null;
};

type RestoredDetectionRule =
  | { type: "file"; path: string; version?: string; exists?: boolean }
  | { type: "registry"; key: string; valueName?: string; equals?: string; exists?: boolean }
  | { type: "msi"; productCode: string };

const normaliseDetectionRules = (rules: unknown): ReadonlyArray<RestoredDetectionRule> | null => {
  if (!Array.isArray(rules)) return null;

  const normalised: RestoredDetectionRule[] = [];

  for (const raw of rules) {
    if (!raw || typeof raw !== "object") continue;

    const rule = raw as RawDetectionRule;

    if (rule.type === "file") {
      const path = text(typeof rule.path === "string" ? rule.path : null, 4096);
      const version = text(typeof rule.version === "string" ? rule.version : null, 64);

      if (!path) continue;

      normalised.push({
        type: "file",
        path,
        ...(version ? { version } : {}),
        ...(typeof rule.exists === "boolean" ? { exists: rule.exists } : {}),
      });
      continue;
    }

    if (rule.type === "registry") {
      const key = text(typeof rule.key === "string" ? rule.key : null, 4096);
      const valueName = text(typeof rule.valueName === "string" ? rule.valueName : null, 255);
      const equals = text(typeof rule.equals === "string" ? rule.equals : null, 4096);

      if (!key) continue;

      normalised.push({
        type: "registry",
        key,
        ...(valueName ? { valueName } : {}),
        ...(equals ? { equals } : {}),
        ...(typeof rule.exists === "boolean" ? { exists: rule.exists } : {}),
      });
      continue;
    }

    if (rule.type === "msi") {
      const productCode = text(typeof rule.productCode === "string" ? rule.productCode : null, 64);

      if (!productCode || !GUID.test(productCode)) continue;

      normalised.push({ type: "msi", productCode });
    }
  }

  return normalised.length > 0 ? normalised : null;
};

const normaliseSuccessCodes = (codes: ReadonlyArray<number> | null | undefined) => {
  if (!codes) return null;

  const normalised = [
    ...new Set(
      codes.filter((code) => Number.isSafeInteger(code) && code >= 0 && code <= 1_000_000),
    ),
  ].slice(0, 32);

  return normalised.length > 0 ? normalised : null;
};

const normaliseDependencies = (dependencies: ReadonlyArray<string> | null | undefined) => {
  if (!dependencies) return null;

  const normalised = dependencies
    .flatMap((value) => {
      const url = text(value, 2048);

      if (!url) return [];

      try {
        return new URL(url).protocol === "https:" ? [url] : [];
      } catch {
        return [];
      }
    })
    .slice(0, 32);

  return normalised.length > 0 ? normalised : null;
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

      const appleAccount = text(row.appleAccount, 320)?.toLowerCase() ?? null;

      if (appleAccount && (!appleAccount.includes("@") || /\s/.test(appleAccount)))
        return yield* Effect.fail(invalid("A directory user has an invalid Apple Account"));

      parsedDirectoryUsers.push({
        email,
        name: text(row.name, 255) ?? email,
        appleAccount,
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
        selfServiceDescription: text(application.selfServiceDescription, 2_000),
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
          windowsKind:
            installer.windowsKind && WINDOWS_KINDS.has(installer.windowsKind)
              ? installer.windowsKind
              : null,
          installCommand: text(installer.installCommand, 20_000),
          uninstallCommand: text(installer.uninstallCommand, 20_000),
          installContext:
            installer.installContext === "system" || installer.installContext === "user"
              ? installer.installContext
              : null,
          detectionRules: normaliseDetectionRules(installer.detectionRules),
          dependencies: normaliseDependencies(installer.dependencies),
          successReturnCodes: normaliseSuccessCodes(installer.successReturnCodes),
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

const toApplied = (applied: ReturnType<typeof restoreApplied>): TenantRestoreApplied => ({
  counts: applied.counts,
  skippedDevices: applied.skippedDevices,
  skippedDeviceAssignments: applied.skippedDeviceAssignments,
  skippedDirectoryLinks: applied.skippedDirectoryLinks,
  applicationsWithoutFiles: applied.applicationsWithoutFiles,
  ids: applied.ids,
});

/**
 * Apply a parsed bundle inside an existing transaction (or any db-like
 * handle). A cutover that wants the whole configuration in one transaction can
 * call this; the resumable job path calls {@link runRestoreStep} chunk by chunk
 * instead.
 */
export const applyTenantBundle = (
  tx: TenantRestoreTransaction,
  organization: EnterpriseOrganization,
  bundle: ParsedBundle,
  actor: BackupActor,
  timestamp: Date,
  options: { readonly seed?: string } = {},
): Effect.Effect<TenantRestoreApplied, unknown, never> =>
  Effect.gen(function* () {
    const seed = options.seed ?? newRestoreSeed();
    const applied = yield* applyRestoreBundle(tx, {
      organization,
      bundle,
      actor,
      timestamp,
      seed,
    });

    return toApplied(applied);
  });

/**
 * Restore one bundle in its own chunked transactions: every phase chunk
 * commits separately, so the lock window is bounded by one page rather than
 * the whole tenant.
 */
const applyBundle = (
  db: EnterpriseDb,
  organization: EnterpriseOrganization,
  bundle: ParsedBundle,
  actor: BackupActor,
  timestamp: Date,
  seed: string = newRestoreSeed(),
) =>
  Effect.gen(function* () {
    const context = { organization, bundle, actor, timestamp, seed };
    let cursor = initialRestoreCursor();

    for (;;) {
      const step = yield* db.transaction((tx) => runRestoreStep(tx, context, cursor));
      cursor = step.cursor;

      if (step.done) break;
    }

    return toApplied(restoreApplied(bundle, cursor, seed));
  });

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
 * out to be the wrong one. The restore then runs in chunked transactions; the
 * HTTP path uses `runTenantRestoreJob` so a crash resumes from the cursor.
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

/** Object key for a staged uploaded restore bundle. */
export const tenantRestoreInputKey = (organizationId: string, jobId: string): string =>
  `jobs/${organizationId}/${jobId}/input.json`;

export type TenantRestoreJobInput = {
  readonly source: "backup" | "upload";
  readonly backupId?: string;
  /** R2 key of the staged bundle for an uploaded restore. */
  readonly inputKey?: string;
  readonly confirm: string;
};

export type EnqueueTenantRestoreOptions = {
  readonly id?: string;
  readonly organizationId: string;
  readonly actor: BackupActor;
  readonly input: TenantRestoreJobInput;
  readonly now?: Date;
};

/** Queue a restore job. The caller has already validated the bundle/approval. */
export const enqueueTenantRestore = (
  db: EnterpriseDb,
  options: EnqueueTenantRestoreOptions,
): Effect.Effect<{ jobId: string }, TenantJobConflict | unknown> =>
  Effect.gen(function* () {
    yield* assertNoActiveTenantTransfer(db, options.organizationId);

    const job = yield* enqueueTenantJob(db, {
      ...(options.id === undefined ? {} : { id: options.id }),
      organizationId: options.organizationId,
      kind: "restore",
      input: {
        source: options.input.source,
        ...(options.input.backupId === undefined ? {} : { backupId: options.input.backupId }),
        ...(options.input.inputKey === undefined ? {} : { inputKey: options.input.inputKey }),
        confirm: options.input.confirm,
      },
      requestedByAccountId: options.actor.accountId,
      subjectId: options.input.backupId ?? null,
      ...(options.now === undefined ? {} : { now: options.now }),
    });

    return { jobId: job.id };
  });

const restoreKeyTotal = (bundle: ParsedBundle): number =>
  bundle.policies.length +
  bundle.groups.length * 5 +
  bundle.directoryUsers.length +
  bundle.userAssignments.length +
  bundle.userGroupAssignments.length +
  bundle.applications.length +
  bundle.deviceAssignments.length +
  bundle.preRegistrations.length +
  4;

/**
 * Drive one durable restore job. The first attempt takes the pinned snapshot,
 * parses and validates the bundle, then every later chunk commits its rows and
 * its cursor in one transaction.
 */
export const runTenantRestoreJob = (
  db: EnterpriseDb,
  job: TenantJobRow,
  now: Date,
): Effect.Effect<TenantBundleRestoreResult, unknown, R2> =>
  Effect.gen(function* () {
    const organization = yield* db.query.organization.findFirst({
      where: { id: job.organizationId },
    });

    if (!organization)
      throw new TenantRestoreError({
        reason: "write_failed",
        message: "Tenant not found",
      });

    const input = (job.input ?? {}) as Partial<TenantRestoreJobInput>;

    if (input.source !== "backup" && input.source !== "upload")
      throw new TenantRestoreError({ reason: "invalid_bundle", message: "Missing restore source" });

    const accountRows = job.requestedByAccountId
      ? yield* db
          .select({ email: schema.account.email })
          .from(schema.account)
          .where(eq(schema.account.id, job.requestedByAccountId))
          .limit(1)
      : [];

    const actor: BackupActor = {
      accountId: job.requestedByAccountId ?? "system",
      email: accountRows[0]?.email ?? "",
    };

    const state = job.cursor?.state;
    const storedCursor = state?.restore as RestoreCursor | undefined;
    const storedPreRestoreBackupId =
      (state?.preRestoreBackupId as string | null | undefined) ??
      storedCursor?.preRestoreBackupId ??
      null;

    // Validate the source before the pinned snapshot: a missing backup id or a
    // malformed uploaded bundle must not burn a retention-exempt snapshot.
    const text =
      input.source === "backup"
        ? (yield* readTenantBackup(db, organization.id, input.backupId ?? "")).text
        : yield* Effect.gen(function* () {
            if (!input.inputKey)
              return yield* Effect.fail(
                new TenantRestoreError({
                  reason: "invalid_bundle",
                  message: "The uploaded restore input is missing",
                }),
              );

            const r2 = yield* R2;
            const object = yield* r2.get(input.inputKey);
            return yield* Effect.tryPromise(() => object.text());
          });

    const bundle = yield* parseBundleForTenant(db, organization, text);

    if ((input.confirm ?? "") !== organization.slug)
      return yield* Effect.fail(
        new TenantRestoreError({
          reason: "invalid_bundle",
          message: "Type the tenant slug to confirm this restore",
        }),
      );

    // The snapshot is the only irreversible side effect before the first data
    // chunk; remember it across attempts so a crash does not create a second.
    let preRestoreBackupId = storedPreRestoreBackupId;

    if (!preRestoreBackupId) {
      const snapshot = yield* withTenantJobHeartbeat(
        db,
        job,
        runTenantBackup(db, organization.id, "manual", {
          retention: "pinned",
          actor,
          now,
        }),
      );

      if (snapshot.status !== "succeeded")
        throw new TenantRestoreError({
          reason: "snapshot_failed",
          message: `Could not take a pre-restore snapshot: ${
            snapshot.error ?? "the backup run failed"
          }`,
        });

      preRestoreBackupId = snapshot.id;
    }

    const seed = job.id;
    const context = { organization, bundle, actor, timestamp: now, seed };
    let cursor = storedCursor ?? initialRestoreCursor(preRestoreBackupId);

    // Persist the prepared state before the first write chunk: the snapshot id
    // must survive a crash even if the process dies during `reset`.
    yield* updateTenantJobStep(
      db,
      job,
      {
        phase: "restore",
        offset: 0,
        parts: 0,
        bytes: 0,
        state: { restore: cursor },
      },
      { phase: cursor.phase, processed: 0, total: restoreKeyTotal(bundle) },
      now,
    );

    for (;;) {
      const step = yield* db.transaction((tx) =>
        Effect.gen(function* () {
          const value = yield* runRestoreStep(tx, context, cursor);

          // The row write is fenced on this worker's claim and shares the
          // chunk's transaction, so a superseded worker rolls its data back.
          yield* updateTenantJobStep(
            tx,
            job,
            {
              phase: "restore",
              offset: value.cursor.offset,
              parts: 0,
              bytes: 0,
              state: { restore: value.cursor },
            },
            {
              phase: value.cursor.phase,
              processed: value.cursor.offset,
              total: restoreKeyTotal(bundle),
            },
            now,
          );

          return value;
        }),
      );

      cursor = step.cursor;

      if (step.done) break;
    }

    const applied = restoreApplied(bundle, cursor, seed);

    yield* db.insert(schema.auditLog).values({
      id: AuditId.make(),
      organizationId: organization.id,
      actorAccountId: actor.accountId === "system" ? null : actor.accountId,
      actorEmail: actor.email || null,
      action: "tenant.restored",
      targetType: "tenant",
      targetId: organization.id,
      metadata: {
        jobId: job.id,
        ...(input.source === "backup"
          ? { backupId: input.backupId ?? null }
          : { source: "upload" }),
        preRestoreBackupId,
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
      createdAt: now,
    });

    return {
      preRestoreBackupId,
      restoredAt: now.toISOString(),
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
