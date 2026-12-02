import { Effect, Option, Schema } from "effect";
import { and, asc, eq, gt, inArray, isNull, lt, or } from "drizzle-orm";
import {
  DEFAULT_ENTRA_COMPLIANCE_CONFIG,
  EntraComplianceRule,
  applyEntraComplianceRuleGrace,
  buildEntraComplianceReport,
  completeEntraComplianceRule,
  deriveEntraCompliance,
  entraComplianceReasonFingerprint,
  entraDeviceMapping,
  mergeEntraComplianceConfig,
  osPolicyPlatformForDevice,
  osPolicyRuleFromRow,
  deriveOsCompliance,
  parseStorageBytes,
} from "@mattrax/enterprise-domain";
import type {
  EntraComplianceConfig,
  EntraComplianceDeviceStatus,
  EntraComplianceEvidence,
  EntraComplianceState,
  EntraComplianceSyncResult,
  EntraCompliancePlatform,
  OsPolicyRule,
} from "@mattrax/enterprise-domain";
import type { AzureGraphService } from "@mattrax/azure-graph";

/**
 * The Graph surface compliance reporting needs. Kept narrow so a host (and a
 * test) can inject only these calls without faking the whole directory client.
 */
export type EntraComplianceGraph = Pick<
  AzureGraphService,
  "findEntraDeviceByAzureAdDeviceId" | "setEntraDeviceCompliance"
>;
import { enqueueWebhookEvent } from "@mattrax/mdm-core";
import { resolveEffectivePoliciesForDevices, systemAuditId, systemAuditValues } from "@mattrax/mdm-core";
import { schema as s } from "../schema.ts";
import type { EnterpriseDb, EnterpriseDevice } from "../schema.ts";
import { loadDeviceSnapshots } from "../Dashboard/dashboardQuery.ts";
import type { DeviceDashboardSnapshot } from "../Dashboard/dashboardQuery.ts";

/**
 * Report Mattrax device compliance to Microsoft Entra ID.
 *
 * Evaluation is pure (see @mattrax/enterprise-domain/entraCompliance); this
 * module owns persistence, transition detection, retries, tenant isolation and
 * delivery. Delivery has two independent paths:
 *
 * - Windows: Microsoft Graph PATCH /devices/{id} with isCompliant and
 *   isManaged, after matching the device's AADDeviceID to an Entra device
 *   object. Graph accepts this only from Intune or an approved MDM app.
 * - Everything else (and optionally Windows): a
 *   device.entra_compliance_changed webhook carrying the provider-shaped
 *   report. This is the operator bridge until Microsoft's Partner Compliance
 *   Management onboarding exists; it is not Conditional Access by itself.
 *
 * Nothing is sent for a tenant whose config row is absent or disabled, and no
 * query crosses an organisation boundary.
 */

export const ENTRA_COMPLIANCE_WEBHOOK_EVENT = "device.entra_compliance_changed" as const;

/** First retry delay; doubles per consecutive failure, capped at an hour. */
export const ENTRA_COMPLIANCE_RETRY_BASE_MS = 30_000;

export const ENTRA_COMPLIANCE_RETRY_MAX_MS = 60 * 60_000;

export const entraComplianceRetryDelayMs = (attempts: number): number =>
  Math.min(
    ENTRA_COMPLIANCE_RETRY_MAX_MS,
    ENTRA_COMPLIANCE_RETRY_BASE_MS * 2 ** Math.max(0, Math.min(attempts - 1, 10)),
  );

type ConfigRow = typeof s.entraComplianceConfig.$inferSelect;

type DeviceStateRow = typeof s.entraComplianceDevice.$inferSelect;

/** Accept Drizzle's Effect driver and the in-memory test builder alike. */
const queryEffect = <A, E, R>(builder: Effect.Effect<A, E, R>): Effect.Effect<A, E, R> =>
  Effect.gen(function* () {
    return yield* builder;
  });

const PLATFORMS = new Set<EntraCompliancePlatform>([
  "macos",
  "ios",
  "ipados",
  "windows",
  "android",
]);

const HEALTH_LEVELS = new Set(["healthy", "attention", "missing", "critical", "unknown"]);

const stringArray = (value: unknown): string[] =>
  Array.isArray(value) ? value.filter((item): item is string => typeof item === "string") : [];

/**
 * Decode a stored rule list. A row written by a newer build is an explicit
 * failure rather than a silent fallback to defaults: dropping the operator's
 * policy would change compliance without anyone asking.
 */
const rulesFromColumn = (
  value: ReadonlyArray<unknown>,
): ReadonlyArray<EntraComplianceConfig["rules"][number]> => {
  const unknown: string[] = [];
  const decoded = value.flatMap((item) => {
    const rule = Option.getOrUndefined(Schema.decodeUnknownOption(EntraComplianceRule)(item));

    if (rule) return [completeEntraComplianceRule(rule)];

    unknown.push(
      item && typeof item === "object" && "id" in item ? String(item.id) : "unreadable rule",
    );

    return [];
  });

  if (unknown.length > 0)
    throw new Error(`Unrecognised Entra compliance rule ids: ${unknown.join(", ")}.`);

  return decoded;
};

/**
 * The legacy rule list is built from `includeOsPolicy` alone. The old mapping
 * never enforced `managed`, so adding it here would newly fail Apple BYOD
 * devices for a tenant that never opted in.
 */
const legacyRules = (includeOsPolicy: boolean): EntraComplianceConfig["rules"] =>
  includeOsPolicy
    ? [completeEntraComplianceRule({ id: "osMinimum", enabled: true, graceMinutes: 0 })]
    : [];

const configFromRow = (row: ConfigRow | undefined): EntraComplianceConfig => {
  if (!row) return DEFAULT_ENTRA_COMPLIANCE_CONFIG;

  // A missing column means "use the default"; an explicitly empty array means
  // the operator disabled every platform/health level and must stay empty.
  const platforms =
    row.platforms === null || row.platforms === undefined
      ? [...DEFAULT_ENTRA_COMPLIANCE_CONFIG.platforms]
      : stringArray(row.platforms).filter((value): value is EntraCompliancePlatform =>
          PLATFORMS.has(value as EntraCompliancePlatform),
        );
  const healthLevels =
    row.compliantHealthLevels === null || row.compliantHealthLevels === undefined
      ? [...DEFAULT_ENTRA_COMPLIANCE_CONFIG.compliantHealthLevels]
      : stringArray(row.compliantHealthLevels).filter((value) => HEALTH_LEVELS.has(value));
  const storedRules = Array.isArray(row.rules) ? rulesFromColumn(row.rules) : null;
  const rules = storedRules ?? legacyRules(row.includeOsPolicy);
  // The rule list is authoritative once it exists, so a legacy `includeOsPolicy`
  // cannot contradict a disabled/enabled `osMinimum` rule.
  const includeOsPolicy =
    storedRules === null
      ? row.includeOsPolicy
      : storedRules.some((rule) => rule.id === "osMinimum" && rule.enabled);

  return {
    enabled: row.enabled,
    platforms,
    compliantHealthLevels: healthLevels as EntraComplianceConfig["compliantHealthLevels"],
    includeOsPolicy,
    unknownIsNonCompliant: row.unknownIsNonCompliant,
    gracePeriodMinutes: row.gracePeriodMinutes,
    rules,
    reportWebhook: row.reportWebhook,
    reportWindowsGraph: row.reportWindowsGraph,
    windowsGraphAcknowledged: row.windowsGraphAcknowledged,
    syncIntervalMinutes: row.syncIntervalMinutes,
  };
};

export const loadEntraComplianceConfig = (
  db: EnterpriseDb,
  organizationId: string,
): Effect.Effect<
  { readonly row: ConfigRow | null; readonly config: EntraComplianceConfig },
  unknown
> =>
  Effect.gen(function* () {
    const rows = yield* db
      .select()
      .from(s.entraComplianceConfig)
      .where(eq(s.entraComplianceConfig.organizationId, organizationId))
      .limit(1);

    return yield* Effect.try({
      try: () => ({ row: rows[0] ?? null, config: configFromRow(rows[0]) }),
      catch: (error) => error,
    });
  });

/** A crashed isolate must not wedge a tenant's reporting slot forever. */
export const ENTRA_COMPLIANCE_LOCK_STALE_MS = 15 * 60_000;

/**
 * Claim the tenant's reporting slot. The read and conditional update are
 * deliberately separate statements: the affected-row count is the authority,
 * so two manual clicks or a manual click racing the sweep cannot both run.
 */
export const acquireEntraComplianceLock = (input: {
  readonly db: EnterpriseDb;
  readonly organizationId: string;
  readonly now: Date;
  readonly staleAfterMs?: number;
}): Effect.Effect<"acquired" | "locked" | "missing", unknown> =>
  Effect.gen(function* () {
    const row = (yield* input.db
      .select()
      .from(s.entraComplianceConfig)
      .where(eq(s.entraComplianceConfig.organizationId, input.organizationId))
      .limit(1))[0];

    if (!row) return "missing" as const;

    const staleAfterMs = input.staleAfterMs ?? ENTRA_COMPLIANCE_LOCK_STALE_MS;
    const cutoff = new Date(input.now.getTime() - staleAfterMs);

    if (
      row.lockedAt != null &&
      new Date(row.lockedAt).getTime() > cutoff.getTime()
    )
      return "locked" as const;

    const claimed = yield* input.db
      .update(s.entraComplianceConfig)
      .set({ lockedAt: input.now, updatedAt: input.now })
      .where(
        and(
          eq(s.entraComplianceConfig.organizationId, input.organizationId),
          or(
            isNull(s.entraComplianceConfig.lockedAt),
            lt(s.entraComplianceConfig.lockedAt, cutoff),
          ),
        ),
      );

    return claimed.affectedRows > 0 ? ("acquired" as const) : ("locked" as const);
  });

/** Persist a PATCH, creating the row when absent. */
export const saveEntraComplianceConfig = (input: {
  readonly db: EnterpriseDb;
  readonly organizationId: string;
  readonly row: ConfigRow | null;
  readonly config: EntraComplianceConfig;
  readonly now: Date;
}): Effect.Effect<void, unknown> =>
  Effect.gen(function* () {
    const { db, organizationId, row, config, now } = input;
    const nextSyncAt =
      config.enabled && config.syncIntervalMinutes > 0
        ? new Date(now.getTime() + config.syncIntervalMinutes * 60_000)
        : null;

    if (row)
      yield* db
        .update(s.entraComplianceConfig)
        .set({
          enabled: config.enabled,
          platforms: [...config.platforms],
          compliantHealthLevels: [...config.compliantHealthLevels],
          includeOsPolicy: config.includeOsPolicy,
          unknownIsNonCompliant: config.unknownIsNonCompliant,
          gracePeriodMinutes: config.gracePeriodMinutes,
          rules: [...config.rules],
          reportWebhook: config.reportWebhook,
          reportWindowsGraph: config.reportWindowsGraph,
          windowsGraphAcknowledged: config.windowsGraphAcknowledged,
          syncIntervalMinutes: config.syncIntervalMinutes,
          nextSyncAt,
          updatedAt: now,
        })
        .where(eq(s.entraComplianceConfig.organizationId, organizationId));
    else
      yield* db.insert(s.entraComplianceConfig).values({
        organizationId,
        enabled: config.enabled,
        platforms: [...config.platforms],
        compliantHealthLevels: [...config.compliantHealthLevels],
        includeOsPolicy: config.includeOsPolicy,
        unknownIsNonCompliant: config.unknownIsNonCompliant,
        gracePeriodMinutes: config.gracePeriodMinutes,
        rules: [...config.rules],
        reportWebhook: config.reportWebhook,
        reportWindowsGraph: config.reportWindowsGraph,
        windowsGraphAcknowledged: config.windowsGraphAcknowledged,
        syncIntervalMinutes: config.syncIntervalMinutes,
        nextSyncAt,
        createdAt: now,
        updatedAt: now,
      });
  });

/** A PATCH merged over the current row, validated by the API layer. */
export const patchEntraComplianceConfig = (input: {
  readonly db: EnterpriseDb;
  readonly organizationId: string;
  readonly patch: Parameters<typeof mergeEntraComplianceConfig>[1];
  readonly now?: Date;
}): Effect.Effect<
  { readonly row: ConfigRow | null; readonly config: EntraComplianceConfig },
  unknown
> =>
  Effect.gen(function* () {
    const current = yield* loadEntraComplianceConfig(input.db, input.organizationId);
    const config = mergeEntraComplianceConfig(current.config, input.patch);
    const now = input.now ?? new Date();

    yield* saveEntraComplianceConfig({
      db: input.db,
      organizationId: input.organizationId,
      row: current.row,
      config,
      now,
    });

    return { row: current.row, config };
  });

const loadOsPolicyRules = (
  db: EnterpriseDb,
  organizationId: string,
): Effect.Effect<ReadonlyArray<OsPolicyRule>, unknown> =>
  Effect.map(
    queryEffect(
      db
        .select({
          platform: s.tenantOsPolicy.platform,
          minimumVersion: s.tenantOsPolicy.minimumVersion,
          enforcement: s.tenantOsPolicy.enforcement,
          deferralDays: s.tenantOsPolicy.deferralDays,
          updatedAt: s.tenantOsPolicy.updatedAt,
        })
        .from(s.tenantOsPolicy)
        .where(eq(s.tenantOsPolicy.organizationId, organizationId)),
    ),
    (rows) => rows.map(osPolicyRuleFromRow),
  );

const loadDeviceState = (
  db: EnterpriseDb,
  organizationId: string,
  deviceIds?: ReadonlyArray<string>,
): Effect.Effect<ReadonlyMap<string, DeviceStateRow>, unknown> =>
  Effect.map(
    queryEffect(
      db
        .select()
        .from(s.entraComplianceDevice)
        .where(
          deviceIds === undefined
            ? eq(s.entraComplianceDevice.organizationId, organizationId)
            : and(
                eq(s.entraComplianceDevice.organizationId, organizationId),
                deviceIds.length > 0
                  ? inArray(s.entraComplianceDevice.deviceId, [...deviceIds])
                  : undefined,
              ),
        ),
    ),
    (rows) => new Map(rows.map((row) => [row.deviceId, row] as const)),
  );

type EvaluatedDevice = {
  readonly device: EnterpriseDevice;
  readonly status: EntraComplianceDeviceStatus;
  readonly platform: EntraCompliancePlatform | null;
  readonly reasons: EntraComplianceDeviceStatus["reasons"];
  readonly mapping: ReturnType<typeof deriveEntraCompliance>["mapping"];
  readonly nonCompliantSince: Date | null;
  readonly ruleNonCompliantSince: Readonly<Record<string, string>>;
  readonly lastGraphState: EntraComplianceState | null;
  readonly lastWebhookState: EntraComplianceState | null;
  /** Set when this device failed evaluation; sync must skip its delivery. */
  readonly error: string | null;
};

const TRUE_ATTRIBUTE_VALUES = new Set([
  "true",
  "1",
  "yes",
  "on",
  "enabled",
  "present",
  "installed",
]);
const FALSE_ATTRIBUTE_VALUES = new Set([
  "false",
  "0",
  "no",
  "off",
  "disabled",
  "missing",
  "absent",
]);

/** Read a tenant attribute as a boolean; null when it was not reported. */
const booleanAttribute = (
  attributes: ReadonlyMap<string, string>,
  keys: ReadonlyArray<string>,
): boolean | null => {
  for (const key of keys) {
    const raw = attributes.get(key)?.trim().toLowerCase();

    if (!raw) continue;
    if (TRUE_ATTRIBUTE_VALUES.has(raw)) return true;
    if (FALSE_ATTRIBUTE_VALUES.has(raw)) return false;
  }

  return null;
};

const ruleGraceFromRow = (value: unknown): Record<string, string> =>
  value && typeof value === "object" && !Array.isArray(value)
    ? Object.fromEntries(
        Object.entries(value).filter((entry): entry is [string, string] => {
          return typeof entry[1] === "string";
        }),
      )
    : {};

const enabledRuleIds = (config: EntraComplianceConfig) =>
  new Set(config.rules.filter((rule) => rule.enabled).map((rule) => rule.id));

/**
 * Resolve every candidate device's effective configuration kinds in one pass.
 *
 * The per-device resolver re-reads the assignment graph for each device, which
 * turns a fleet preview into an N+1. This loads the tenant's graph once and
 * runs the same pure resolver over the candidate set, so the result is
 * identical to delivery but bounded by one query wave.
 */
const loadProfileKindsForDevices = (input: {
  readonly db: EnterpriseDb;
  readonly organizationId: string;
  readonly devices: ReadonlyArray<EnterpriseDevice>;
}): Effect.Effect<ReadonlyMap<string, ReadonlyArray<string>>, unknown> =>
  Effect.gen(function* () {
    const devices = input.devices;
    const ids = devices.map((device) => device.id);

    if (ids.length === 0) return new Map<string, ReadonlyArray<string>>();

    const [
      policies,
      groups,
      groupDeviceRows,
      exclusionRows,
      groupPolicyRows,
      devicePolicyRows,
      deviceUserRows,
      userGroups,
      userGroupMemberRows,
      userPolicyRows,
      userGroupPolicyRows,
    ] = yield* Effect.all(
      [
        queryEffect(
          input.db
            .select({
              id: s.policy.id,
              name: s.policy.name,
              priority: s.policy.priority,
              enabled: s.policy.enabled,
              updatedAt: s.policy.updatedAt,
            })
            .from(s.policy)
            .where(eq(s.policy.organizationId, input.organizationId)),
        ),
        queryEffect(
          input.db
            .select({ id: s.enterpriseGroup.id, name: s.enterpriseGroup.name })
            .from(s.enterpriseGroup)
            .where(eq(s.enterpriseGroup.organizationId, input.organizationId)),
        ),
        queryEffect(
          input.db
            .select({ groupId: s.groupDevice.groupId, deviceId: s.groupDevice.deviceId })
            .from(s.groupDevice)
            .innerJoin(s.enterpriseGroup, eq(s.enterpriseGroup.id, s.groupDevice.groupId))
            .where(
              and(
                eq(s.enterpriseGroup.organizationId, input.organizationId),
                inArray(s.groupDevice.deviceId, ids),
              ),
            ),
        ),
        queryEffect(
          input.db
            .select({
              groupId: s.groupExclusion.groupId,
              target: s.groupExclusion.target,
              targetId: s.groupExclusion.targetId,
            })
            .from(s.groupExclusion)
            .innerJoin(s.enterpriseGroup, eq(s.enterpriseGroup.id, s.groupExclusion.groupId))
            .where(eq(s.enterpriseGroup.organizationId, input.organizationId)),
        ),
        queryEffect(
          input.db
            .select({
              groupId: s.groupPolicy.groupId,
              policyId: s.groupPolicy.policyId,
              mode: s.groupPolicy.mode,
            })
            .from(s.groupPolicy)
            .innerJoin(s.enterpriseGroup, eq(s.enterpriseGroup.id, s.groupPolicy.groupId))
            .where(eq(s.enterpriseGroup.organizationId, input.organizationId)),
        ),
        queryEffect(
          input.db
            .select({
              deviceId: s.devicePolicy.deviceId,
              policyId: s.devicePolicy.policyId,
              mode: s.devicePolicy.mode,
            })
            .from(s.devicePolicy)
            .innerJoin(s.device, eq(s.device.id, s.devicePolicy.deviceId))
            .where(
              and(
                eq(s.device.organizationId, input.organizationId),
                inArray(s.devicePolicy.deviceId, ids),
              ),
            ),
        ),
        queryEffect(
          input.db
            .select({ deviceId: s.deviceUser.deviceId, userId: s.deviceUser.userId })
            .from(s.deviceUser)
            .where(
              and(
                eq(s.deviceUser.organizationId, input.organizationId),
                inArray(s.deviceUser.deviceId, ids),
              ),
            ),
        ),
        queryEffect(
          input.db
            .select({ id: s.userGroup.id, name: s.userGroup.name })
            .from(s.userGroup)
            .where(eq(s.userGroup.organizationId, input.organizationId)),
        ),
        queryEffect(
          input.db
            .select({
              groupId: s.userGroupMember.groupId,
              userId: s.userGroupMember.userId,
            })
            .from(s.userGroupMember)
            .innerJoin(s.userGroup, eq(s.userGroup.id, s.userGroupMember.groupId))
            .where(eq(s.userGroup.organizationId, input.organizationId)),
        ),
        queryEffect(
          input.db
            .select({
              userId: s.userPolicy.userId,
              policyId: s.userPolicy.policyId,
              mode: s.userPolicy.mode,
            })
            .from(s.userPolicy)
            .where(eq(s.userPolicy.organizationId, input.organizationId)),
        ),
        queryEffect(
          input.db
            .select({
              groupId: s.userGroupPolicy.groupId,
              policyId: s.userGroupPolicy.policyId,
              mode: s.userGroupPolicy.mode,
            })
            .from(s.userGroupPolicy)
            .where(eq(s.userGroupPolicy.organizationId, input.organizationId)),
        ),
      ],
      { concurrency: "unbounded" },
    );

    const policyIds = new Set(policies.map((policy) => policy.id));
    const groupIds = new Set(groups.map((group) => group.id));
    const userGroupIds = new Set(userGroups.map((group) => group.id));
    const deviceIds = new Set(ids);
    const groupDeviceExclusions = new Set(
      exclusionRows
        .filter((row) => row.target === "device")
        .map((row) => row.groupId + ":" + row.targetId),
    );
    const groupMembers = groupDeviceRows.filter(
      (row) =>
        groupIds.has(row.groupId) &&
        deviceIds.has(row.deviceId) &&
        !groupDeviceExclusions.has(row.groupId + ":" + row.deviceId),
    );
    const linkedUsers = deviceUserRows.filter((row) => deviceIds.has(row.deviceId));
    const configurationRows = policyIds.size
      ? yield* queryEffect(
          input.db
            .select({
              policyId: s.configuration.policyId,
              kind: s.configuration.kind,
              scope: s.configuration.scope,
              data: s.configuration.data,
            })
            .from(s.configuration)
            .where(inArray(s.configuration.policyId, [...policyIds])),
        )
      : [];
    const configurations = configurationRows.flatMap((configuration) => {
      const data = Option.getOrUndefined(
        Schema.decodeUnknownOption(Schema.Json)(configuration.data),
      );

      return data === undefined ? [] : [{ ...configuration, data }];
    });

    const scopeDevices = devices.map((device) => ({
      id: device.id,
      name: device.name,
      proto: device.proto,
      osEdition: device.osEdition,
      osVersion: device.osVersion,
      osBuild: device.osBuild,
    }));
    const effective = resolveEffectivePoliciesForDevices(
      {
        policies,
        configurations,
        devices: scopeDevices,
        groups,
        groupAssignments: groupPolicyRows
          .filter((row) => groupIds.has(row.groupId) && policyIds.has(row.policyId))
          .map((row) => ({
            groupId: row.groupId,
            policyId: row.policyId,
            mode: row.mode === "exclude" ? ("exclude" as const) : ("include" as const),
          })),
        groupMembers,
        groupUserExclusions: exclusionRows
          .filter((row) => row.target === "user" && groupIds.has(row.groupId))
          .map((row) => ({ groupId: row.groupId, userId: row.targetId })),
        deviceAssignments: devicePolicyRows
          .filter((row) => policyIds.has(row.policyId))
          .map((row) => ({
            deviceId: row.deviceId,
            policyId: row.policyId,
            mode: row.mode === "exclude" ? ("exclude" as const) : ("include" as const),
          })),
        users: [],
        deviceUsers: linkedUsers,
        userGroups,
        userGroupMembers: userGroupMemberRows.filter(
          (row) => userGroupIds.has(row.groupId) && linkedUsers.some((u) => u.userId === row.userId),
        ),
        userAssignments: userPolicyRows.filter((row) => policyIds.has(row.policyId)),
        userGroupAssignments: userGroupPolicyRows.filter(
          (row) => userGroupIds.has(row.groupId) && policyIds.has(row.policyId),
        ),
      },
      scopeDevices,
    );

    return new Map(
      [...effective].map(([deviceId, policy]) => [
        deviceId,
        policy.configurations.map((configuration) => configuration.kind),
      ]),
    );
  });

/**
 * Build the evidence every rule reads: Apple enrollment state, tenant
 * attributes, installed applications, disk/check-in age and (only when a
 * `requiredProfile` rule is enabled) the device's effective policy kinds.
 */
const loadEntraComplianceEvidence = (input: {
  readonly db: EnterpriseDb;
  readonly organizationId: string;
  readonly config: EntraComplianceConfig;
  readonly snapshots: ReadonlyArray<DeviceDashboardSnapshot>;
  readonly now: Date;
}): Effect.Effect<
  {
    readonly attributes: ReadonlyMap<string, ReadonlyMap<string, string>>;
    readonly apple: ReadonlyMap<
      string,
      { readonly enrollmentMode: string | null; readonly awaitingConfiguration: boolean }
    >;
    readonly profileKinds: ReadonlyMap<string, ReadonlyArray<string>>;
  },
  unknown
> =>
  Effect.gen(function* () {
    const ids = input.snapshots.map((snapshot) => snapshot.row.id);
    const rules = enabledRuleIds(input.config);
    const needsProfileKinds = rules.has("requiredProfile");
    const emptyAttributes = new Map<string, ReadonlyMap<string, string>>();
    const emptyApple = new Map<
      string,
      { readonly enrollmentMode: string | null; readonly awaitingConfiguration: boolean }
    >();
    const emptyProfiles = new Map<string, ReadonlyArray<string>>();

    if (ids.length === 0)
      return {
        attributes: emptyAttributes,
        apple: emptyApple,
        profileKinds: emptyProfiles,
      };

    const [attributeRows, appleRows, profileEntries] = yield* Effect.all(
      [
        queryEffect(
          input.db
            .select({
              deviceId: s.deviceAttribute.deviceId,
              key: s.attributeDefinition.key,
              value: s.deviceAttribute.value,
            })
            .from(s.deviceAttribute)
            .innerJoin(
              s.attributeDefinition,
              eq(s.attributeDefinition.id, s.deviceAttribute.attributeId),
            )
            .where(
              and(
                eq(s.deviceAttribute.organizationId, input.organizationId),
                eq(s.attributeDefinition.organizationId, input.organizationId),
                inArray(s.deviceAttribute.deviceId, ids),
              ),
            ),
        ),
        queryEffect(
          input.db
            .select({
              deviceId: s.deviceApple.deviceId,
              enrollmentMode: s.deviceApple.enrollmentMode,
              awaitingConfiguration: s.deviceApple.awaitingConfiguration,
            })
            .from(s.deviceApple)
            .where(inArray(s.deviceApple.deviceId, ids)),
        ),
        needsProfileKinds
          ? loadProfileKindsForDevices({
              db: input.db,
              organizationId: input.organizationId,
              devices: input.snapshots.map((snapshot) => snapshot.row),
            }).pipe(
              // A broken assignment graph must not abort the whole tenant. The
              // rule then reports unknown per device instead of failing every
              // other device's compliance result.
              Effect.catch((error) =>
                Effect.gen(function* () {
                  yield* Effect.logWarning("Entra requiredProfile resolution failed", {
                    organizationId: input.organizationId,
                    error: String(error).slice(0, 300),
                  });

                  return new Map<string, ReadonlyArray<string>>();
                }),
              ),
            )
          : Effect.succeed(new Map<string, ReadonlyArray<string>>()),
      ],
      { concurrency: "unbounded" },
    );

    const attributes = new Map<string, Map<string, string>>();

    for (const row of attributeRows) {
      const current = attributes.get(row.deviceId) ?? new Map<string, string>();
      current.set(row.key, row.value);
      attributes.set(row.deviceId, current);
    }

    return {
      attributes,
      apple: new Map(
        appleRows.map((row) => [
          row.deviceId,
          {
            enrollmentMode: row.enrollmentMode ?? null,
            awaitingConfiguration: row.awaitingConfiguration,
          },
        ]),
      ),
      profileKinds: new Map(profileEntries),
    };
  });

const diskEncryptionEvidence = (
  row: EnterpriseDevice,
  platform: EntraCompliancePlatform,
  attributes: ReadonlyMap<string, string>,
): EntraComplianceEvidence["encryption"] => {
  if (platform === "windows") {
    const unprotectedVolumes =
      row.bitLockerStatus != null && (row.bitLockerStatus & ((1 << 2) | (1 << 9))) !== 0;

    if (row.bitLockerEnabled === true && !unprotectedVolumes) return "enabled";
    if (row.bitLockerEnabled === false || unprotectedVolumes) return "disabled";

    return "unknown";
  }

  if (platform === "macos")
    return row.fileVaultEnabled === true
      ? "enabled"
      : row.fileVaultEnabled === false
        ? "disabled"
        : "unknown";

  if (platform === "android") {
    const value = booleanAttribute(attributes, ["encrypted", "encryption", "disk_encryption"]);

    return value === null ? "unknown" : value ? "enabled" : "disabled";
  }

  return null;
};

const freeDiskGb = (row: EnterpriseDevice): number | null => {
  const total = parseStorageBytes(row.diskTotal);
  const used = parseStorageBytes(row.diskUsed);

  if (total === null || used === null || total <= 0) return null;

  return Math.max(0, total - used) / 1024 ** 3;
};

const daysSinceCheckIn = (lastSeenAt: Date | string | null, now: Date): number | null => {
  if (!lastSeenAt) return null;

  const seen = lastSeenAt instanceof Date ? lastSeenAt : new Date(lastSeenAt);

  if (Number.isNaN(seen.getTime()) || seen.getTime() <= 0) return null;

  return Math.max(0, (now.getTime() - seen.getTime()) / (24 * 60 * 60 * 1000));
};

/** Load only the devices this evaluation is allowed to touch. */
const loadEvaluationDevices = (input: {
  readonly db: EnterpriseDb;
  readonly organizationId: string;
  readonly deviceId?: string | null;
  readonly limit?: number;
  readonly offset?: number;
}): Effect.Effect<ReadonlyArray<EnterpriseDevice>, unknown> => {
  const where =
    input.deviceId !== null && input.deviceId !== undefined
      ? and(
          eq(s.device.organizationId, input.organizationId),
          eq(s.device.id, input.deviceId),
        )
      : eq(s.device.organizationId, input.organizationId);

  // A non-positive limit is never a request to load everything.
  if (input.limit === undefined)
    return queryEffect(
      input.db
        .select()
        .from(s.device)
        .where(where)
        .orderBy(asc(s.device.name), asc(s.device.id))
        .offset(Math.max(0, input.offset ?? 0)),
    );

  return queryEffect(
    input.db
      .select()
      .from(s.device)
      .where(where)
      .orderBy(asc(s.device.name), asc(s.device.id))
      .limit(Math.max(0, input.limit))
      .offset(Math.max(0, input.offset ?? 0)),
  );
};

const evaluationErrorStatus = (input: {
  readonly device: EnterpriseDevice;
  readonly error: string;
  readonly previous: DeviceStateRow | undefined;
}): EntraComplianceDeviceStatus => {
  const mapping = entraDeviceMapping(input.device);

  return {
    deviceId: input.device.id,
    name: input.device.name,
    platform: osPolicyPlatformForDevice(input.device) as EntraCompliancePlatform | null,
    state: "unknown",
    reportedState: "unknown",
    ruleStates: [],
    reasons: [
      {
        code: "capability.evaluation_failed",
        label: "This device could not be evaluated.",
        source: "capability",
        severity: "error",
      },
    ],
    mapping: {
      status: mapping.status,
      method: mapping.method,
      entraDeviceId: mapping.entraDeviceId,
      serial: mapping.serial,
    },
    lastState: input.previous?.lastState ?? null,
    lastReportedAt: input.previous?.lastReportedAt
      ? new Date(input.previous.lastReportedAt).toISOString()
      : null,
    lastError: input.error.slice(0, 2_000),
    error: input.error.slice(0, 2_000),
    nextAttemptAt: input.previous?.nextAttemptAt
      ? new Date(input.previous.nextAttemptAt).toISOString()
      : null,
  };
};

const evaluateTenantDevices = (input: {
  readonly db: EnterpriseDb;
  readonly organizationId: string;
  readonly config: EntraComplianceConfig;
  readonly now: Date;
  readonly deviceId?: string | null;
  readonly limit?: number;
  readonly offset?: number;
}): Effect.Effect<{ readonly devices: ReadonlyArray<EvaluatedDevice>; readonly truncated: boolean }, unknown> =>
  Effect.gen(function* () {
    const rules = enabledRuleIds(input.config);
    // Ask for one extra row so truncation is a fact, not a guess.
    const candidateLimit =
      input.limit === undefined || input.deviceId ? input.limit : input.limit + 1;
    const candidates = yield* loadEvaluationDevices({
      db: input.db,
      organizationId: input.organizationId,
      deviceId: input.deviceId,
      limit: candidateLimit,
      offset: input.offset,
    });
    const truncated =
      input.limit !== undefined && !input.deviceId && candidates.length > input.limit;
    const devices = truncated ? candidates.slice(0, input.limit) : candidates;
    const [snapshots, osRules, stateByDevice] = yield* Effect.all(
      [
        loadDeviceSnapshots(input.db, input.organizationId, devices, {
          includeApplications: rules.has("requiredApp"),
          now: input.now,
        }),
        loadOsPolicyRules(input.db, input.organizationId),
        loadDeviceState(
          input.db,
          input.organizationId,
          devices.map((device) => device.id),
        ),
      ],
      { concurrency: "unbounded" },
    );
    const evidence = yield* loadEntraComplianceEvidence({
      db: input.db,
      organizationId: input.organizationId,
      config: input.config,
      snapshots,
      now: input.now,
    });
    const evaluated: EvaluatedDevice[] = [];

    for (const snapshot of snapshots) {
      const row = snapshot.row;
      const previous = stateByDevice.get(row.id);

      try {
        const platform = osPolicyPlatformForDevice(row) as EntraCompliancePlatform | null;

        if (!platform) continue;

        const attributes = evidence.attributes.get(row.id) ?? new Map<string, string>();
        const apple = evidence.apple.get(row.id);
        const compromised = booleanAttribute(
          attributes,
          platform === "android"
            ? ["rooted", "root", "compromised"]
            : ["jailbroken", "jailbreak", "compromised"],
        );
        const osCompliance = deriveOsCompliance(
          {
            proto: row.proto,
            osVersion: row.osVersion,
            osEdition: row.osEdition,
            model: row.model,
            osUpdateInstallState: row.osUpdateInstallState,
            osUpdatePendingVersion: row.osUpdatePendingVersion,
          },
          osRules,
          null,
        );
        const result = deriveEntraCompliance({
          device: row,
          health: snapshot.health,
          osCompliance,
          config: input.config,
          evidence: {
            appleEnrollmentMode:
              apple?.enrollmentMode === "user" || apple?.enrollmentMode === "device"
                ? apple.enrollmentMode
                : null,
            awaitingConfiguration: apple?.awaitingConfiguration ?? null,
            supervised: booleanAttribute(attributes, ["supervised", "apple_supervised"]),
            encryption: diskEncryptionEvidence(row, platform, attributes),
            passcodeSet:
              row.passcodePresent !== null && row.passcodePresent !== undefined
                ? row.passcodePresent
                : (row.passcodeCompliant ??
                  booleanAttribute(attributes, ["passcode", "passcode_set"])),
            firewallEnabled: booleanAttribute(attributes, ["firewall", "firewall_enabled"]),
            compromised,
            daysSinceCheckIn: daysSinceCheckIn(row.lastSeenAt, input.now),
            freeDiskGb: freeDiskGb(row),
            installedAppIds: snapshot.applications.map((application) => application.bundleId),
            appInventoryReported:
              snapshot.applications.length > 0 || row.applicationsUpdatedAt != null,
            profileKinds: evidence.profileKinds.get(row.id) ?? null,
          },
        });

        if (!result.platform) continue;

        const grace = applyEntraComplianceRuleGrace({
          result,
          config: input.config,
          nonCompliantSince: previous?.nonCompliantSince ?? null,
          ruleNonCompliantSince: ruleGraceFromRow(previous?.ruleNonCompliantSince),
          now: input.now,
        });

        evaluated.push({
          device: row,
          platform: result.platform,
          reasons: grace.reasons,
          mapping: result.mapping,
          nonCompliantSince: grace.nonCompliantSince,
          ruleNonCompliantSince: grace.ruleNonCompliantSince,
          lastGraphState: previous?.lastGraphState ?? null,
          lastWebhookState: previous?.lastWebhookState ?? null,
          error: null,
          status: {
            deviceId: row.id,
            name: row.name,
            platform: result.platform,
            state: result.state,
            reportedState: grace.state,
            ruleStates: result.ruleOutcomes.map((outcome) => ({
              id: outcome.id,
              state: outcome.state,
            })),
            reasons: grace.reasons,
            mapping: {
              status: result.mapping.status,
              method: result.mapping.method,
              entraDeviceId: result.mapping.entraDeviceId,
              serial: result.mapping.serial,
            },
            lastState: previous?.lastState ?? null,
            lastReportedAt: previous?.lastReportedAt
              ? new Date(previous.lastReportedAt).toISOString()
              : null,
            lastError: previous?.lastError ?? null,
            error: null,
            nextAttemptAt: previous?.nextAttemptAt
              ? new Date(previous.nextAttemptAt).toISOString()
              : null,
          } satisfies EntraComplianceDeviceStatus,
        });
      } catch (error) {
        const message = error instanceof Error ? error.message : String(error);
        const status = evaluationErrorStatus({ device: row, error: message, previous });

        evaluated.push({
          device: row,
          platform: osPolicyPlatformForDevice(row) as EntraCompliancePlatform | null,
          reasons: status.reasons,
          mapping: {
            status: status.mapping.status,
            method: status.mapping.method,
            entraDeviceId: status.mapping.entraDeviceId,
            serial: status.mapping.serial,
          },
          nonCompliantSince: previous?.nonCompliantSince ?? null,
          ruleNonCompliantSince: ruleGraceFromRow(previous?.ruleNonCompliantSince),
          lastGraphState: previous?.lastGraphState ?? null,
          lastWebhookState: previous?.lastWebhookState ?? null,
          error: message,
          status,
        });
      }
    }

    return { devices: evaluated, truncated };
  });

export type EntraCompliancePreview = {
  readonly generatedAt: string;
  readonly truncated: boolean;
  readonly devices: ReadonlyArray<EntraComplianceDeviceStatus>;
};

/** "What would be sent", without writing or calling Graph/webhooks. */
export const previewTenantEntraCompliance = (input: {
  readonly db: EnterpriseDb;
  readonly organizationId: string;
  readonly now?: Date;
  readonly limit?: number;
  readonly offset?: number;
  /** Restrict evaluation to one device; no other device row is loaded. */
  readonly deviceId?: string | null;
}): Effect.Effect<EntraCompliancePreview, unknown> =>
  Effect.gen(function* () {
    const now = input.now ?? new Date();
    const limit = Math.max(1, Math.min(input.limit ?? 200, 10_000));
    const offset = Math.max(0, input.offset ?? 0);
    const { config } = yield* loadEntraComplianceConfig(input.db, input.organizationId);
    const evaluated = yield* evaluateTenantDevices({
      db: input.db,
      organizationId: input.organizationId,
      config,
      now,
      deviceId: input.deviceId ?? null,
      // A single-device view is exactly one row and never needs a page probe.
      limit: input.deviceId ? undefined : limit,
      offset: input.deviceId ? 0 : offset,
    });

    return {
      generatedAt: now.toISOString(),
      truncated: input.deviceId ? false : evaluated.truncated,
      devices: evaluated.devices.map((item) => item.status),
    };
  });

export const entraComplianceCounts = (devices: ReadonlyArray<EntraComplianceDeviceStatus>) => ({
  total: devices.length,
  compliant: devices.filter((device) => device.reportedState === "compliant").length,
  nonCompliant: devices.filter((device) => device.reportedState === "non-compliant").length,
  unknown: devices.filter((device) => device.reportedState === "unknown").length,
  notApplicable: devices.filter((device) => device.reportedState === "not-applicable").length,
});

type DeliveryChannel = "graph" | "webhook";

type DeliveryResult =
  | { readonly channel: DeliveryChannel; readonly status: "reported" }
  | { readonly channel: DeliveryChannel; readonly status: "skipped"; readonly reason: string }
  | { readonly channel: DeliveryChannel; readonly status: "failed"; readonly message: string };

const auditEntraCompliance = (
  db: EnterpriseDb,
  input: {
    readonly organizationId: string;
    readonly action: string;
    readonly deviceId: string;
    readonly deviceName: string;
    readonly state: EntraComplianceState;
    readonly previous: EntraComplianceState | null;
    readonly reasons: ReadonlyArray<{ readonly code: string }>;
    readonly now: Date;
    readonly error?: string;
  },
): Effect.Effect<void, unknown> =>
  Effect.gen(function* () {
    yield* db.insert(s.auditLog).values({
      id: systemAuditId(),
      ...systemAuditValues(
        {
          organizationId: input.organizationId,
          action: input.action,
          targetType: "entra",
          targetId: input.organizationId,
          deviceId: input.deviceId,
          category: "system",
          metadata: {
            device: input.deviceName.slice(0, 255),
            state: input.state,
            previous: input.previous,
            reasons: input.reasons.map((item) => item.code).slice(0, 20),
            error: input.error?.slice(0, 500) ?? null,
          },
        },
        { createdAt: input.now },
      ),
      createdAt: input.now,
    });
  });

const deliverGraph = (input: {
  readonly graph: EntraComplianceGraph | undefined;
  /** The tenant's Entra directory id, not the Mattrax organisation id. */
  readonly azureTenantId: string;
  readonly device: EnterpriseDevice;
  readonly state: EntraComplianceState;
  readonly duplicateClaim: boolean;
  readonly now: Date;
}): Effect.Effect<DeliveryResult> =>
  Effect.gen(function* () {
    if (!input.graph)
      return {
        channel: "graph",
        status: "failed",
        message: "Microsoft Graph is not configured for this deployment.",
      } as const;

    const entraDeviceId = input.device.entraDeviceId?.trim();

    if (!entraDeviceId)
      return {
        channel: "graph",
        status: "failed",
        message: "The Windows device has not reported an Entra device id.",
      } as const;

    // Two Mattrax devices claiming one AAD device id would let either one
    // overwrite the other's compliance. Refuse the ambiguous destination.
    if (input.duplicateClaim)
      return {
        channel: "graph",
        status: "failed",
        message: "Another Mattrax device already claims this Entra device id.",
      } as const;

    const match = yield* input.graph.findEntraDeviceByAzureAdDeviceId(
      input.azureTenantId,
      entraDeviceId,
    );

    if (!match)
      return {
        channel: "graph",
        status: "failed",
        message: "No Entra device object matches the reported AADDeviceID.",
      } as const;

    yield* input.graph.setEntraDeviceCompliance(input.azureTenantId, match.id, {
      isCompliant: input.state === "compliant",
      // An unenrolled device is still known to Entra for a while, but it is no
      // longer managed by Mattrax; never keep the managed flag set.
      isManaged: input.device.status === "enrolled",
    });

    return { channel: "graph", status: "reported" } as const;
  }).pipe(
    Effect.catch((error) =>
      Effect.succeed({
        channel: "graph",
        status: "failed",
        message:
          "_tag" in error && typeof error._tag === "string"
            ? "Microsoft Graph " + error._tag + "."
            : "Microsoft Graph request failed.",
      } as const),
    ),
  );

const deliverWebhook = (input: {
  readonly db: EnterpriseDb;
  readonly organizationId: string;
  readonly authSecret: string | undefined;
  readonly device: EnterpriseDevice;
  readonly platform: EntraCompliancePlatform;
  readonly status: EntraComplianceDeviceStatus;
  readonly reasons: ReturnType<typeof deriveEntraCompliance>["reasons"];
  readonly mapping: ReturnType<typeof deriveEntraCompliance>["mapping"];
  readonly now: Date;
}): Effect.Effect<DeliveryResult, unknown> =>
  Effect.gen(function* () {
    if (!input.authSecret)
      return {
        channel: "webhook",
        status: "skipped",
        reason: "No application secret is configured for webhooks.",
      } as const;

    const report = buildEntraComplianceReport({
      device: input.device,
      platform: input.platform,
      mapping: input.mapping,
      evaluatedState: input.status.state,
      state: input.status.reportedState,
      reasons: input.reasons,
      now: input.now,
    });
    const deliveries = yield* enqueueWebhookEvent(
      input.db,
      {
        organizationId: input.organizationId,
        type: ENTRA_COMPLIANCE_WEBHOOK_EVENT,
        occurredAt: input.now,
        data: report as never,
      },
      { authSecret: input.authSecret, now: input.now },
    );

    return deliveries.length > 0
      ? ({ channel: "webhook", status: "reported" } as const)
      : ({
          channel: "webhook",
          status: "skipped",
          reason: "No enabled webhook endpoint subscribes to compliance events.",
        } as const);
  });

const writeDeviceState = (input: {
  readonly db: EnterpriseDb;
  readonly organizationId: string;
  readonly deviceId: string;
  readonly device: EnterpriseDevice;
  readonly previous: DeviceStateRow | undefined;
  readonly status: EntraComplianceDeviceStatus;
  readonly evaluatedState: EntraComplianceState;
  readonly nonCompliantSince: Date | null;
  readonly ruleNonCompliantSince: Readonly<Record<string, string>>;
  readonly now: Date;
  /** Channel state to advance only when that channel actually reported. */
  readonly graphState?: EntraComplianceState;
  readonly webhookState?: EntraComplianceState;
  readonly outcome: "reported" | "failed";
  readonly error?: string;
}): Effect.Effect<void, unknown> =>
  Effect.gen(function* () {
    const { previous } = input;
    const attempts = input.outcome === "failed" ? (previous?.attempts ?? 0) + 1 : 0;
    const nextAttemptAt =
      input.outcome === "failed"
        ? new Date(input.now.getTime() + entraComplianceRetryDelayMs(attempts))
        : null;
    const values = {
      organizationId: input.organizationId,
      deviceId: input.deviceId,
      entraDeviceId: input.device.entraDeviceId?.trim() || null,
      mappingStatus: input.status.mapping.status,
      mappingMethod: input.status.mapping.method,
      lastEvaluatedState: input.evaluatedState,
      lastReasons: input.status.reasons,
      nonCompliantSince: input.nonCompliantSince,
      ruleNonCompliantSince: input.ruleNonCompliantSince,
      lastAttemptedAt: input.now,
      lastError:
        input.outcome === "failed" ? (input.error ?? "Delivery failed.").slice(0, 2_000) : null,
      attempts,
      nextAttemptAt,
      updatedAt: input.now,
      ...(input.graphState !== undefined ? { lastGraphState: input.graphState } : {}),
      ...(input.webhookState !== undefined ? { lastWebhookState: input.webhookState } : {}),
      ...(input.outcome === "reported"
        ? { lastState: input.status.reportedState, lastReportedAt: input.now }
        : {}),
    };

    if (previous)
      yield* input.db
        .update(s.entraComplianceDevice)
        .set(values)
        .where(
          and(
            eq(s.entraComplianceDevice.organizationId, input.organizationId),
            eq(s.entraComplianceDevice.deviceId, input.deviceId),
          ),
        );
    else
      yield* input.db.insert(s.entraComplianceDevice).values({
        ...values,
        createdAt: input.now,
      });
  });

export type EntraComplianceSyncOutcome =
  | ({ readonly status: "ok" } & EntraComplianceSyncResult)
  | {
      readonly status: "disabled" | "not_configured" | "locked";
      readonly message: string;
    }
  | { readonly status: "error"; readonly message: string };

/**
 * Evaluate one tenant and push only the devices whose reported state changed.
 *
 * A failure never rolls back another device: each row has its own backoff, and
 * a tenant-level failure is reported to the caller. Graph throttling surfaces
 * as a recorded failure so the next run retries after the backoff.
 */
export const syncTenantEntraCompliance = (input: {
  readonly db: EnterpriseDb;
  readonly organizationId: string;
  readonly graph?: EntraComplianceGraph;
  readonly authSecret?: string;
  readonly now?: Date;
}): Effect.Effect<EntraComplianceSyncOutcome, unknown> =>
  Effect.gen(function* () {
    const now = input.now ?? new Date();
    const { row, config } = yield* loadEntraComplianceConfig(input.db, input.organizationId);

    if (!row || !config.enabled)
      return { status: "disabled", message: "Entra compliance reporting is disabled." } as const;

    const linked = yield* input.db
      .select({ azureTenantId: s.ssoConfig.azureTenantId })
      .from(s.ssoConfig)
      .where(eq(s.ssoConfig.organizationId, input.organizationId))
      .limit(1);

    const azureTenantId = linked[0]?.azureTenantId?.trim();

    if (!azureTenantId)
      return {
        status: "not_configured",
        message: "Connect Microsoft Entra ID for this tenant before reporting compliance.",
      } as const;

    const lock = yield* acquireEntraComplianceLock({
      db: input.db,
      organizationId: input.organizationId,
      now,
    });

    if (lock === "missing")
      return { status: "disabled", message: "Entra compliance reporting is not configured." } as const;

    if (lock === "locked")
      return {
        status: "locked",
        message: "Entra compliance reporting is already running for this tenant.",
      } as const;

    const evaluated = yield* evaluateTenantDevices({
      db: input.db,
      organizationId: input.organizationId,
      config,
      now,
    });
    const stateByDevice = yield* loadDeviceState(input.db, input.organizationId);

    let changed = 0;
    let reported = 0;
    let failed = 0;
    let skipped = 0;

    // A duplicate AAD device id is ambiguous: updating either Mattrax device
    // would let one fleet member overwrite another's Entra compliance state.
    const claims = new Map<string, number>();

    for (const item of evaluated.devices) {
      const entraDeviceId = item.device.entraDeviceId?.trim();

      if (entraDeviceId) claims.set(entraDeviceId, (claims.get(entraDeviceId) ?? 0) + 1);
    }

    for (const item of evaluated.devices) {
      const previous = stateByDevice.get(item.device.id);

      if (item.error) {
        yield* auditEntraCompliance(input.db, {
          organizationId: input.organizationId,
          action: "entra.compliance_evaluation_failed",
          deviceId: item.device.id,
          deviceName: item.device.name,
          state: "unknown",
          previous: previous?.lastState ?? null,
          reasons: item.reasons,
          now,
          error: item.error,
        });
        skipped++;
        continue;
      }

      if (!item.platform) {
        skipped++;
        continue;
      }

      const graphEligible =
        item.platform === "windows" && config.reportWindowsGraph && config.windowsGraphAcknowledged;
      const knownState =
        item.status.reportedState === "compliant" ||
        item.status.reportedState === "non-compliant";
      // Clear a stale Entra value when a previously-reported device becomes
      // unknown/not-applicable, but never create a first-time blocking report.
      const graphNeeded =
        graphEligible &&
        item.lastGraphState !== item.status.reportedState &&
        (knownState || item.lastGraphState !== null);
      const webhookNeeded =
        config.reportWebhook && item.lastWebhookState !== item.status.reportedState;

      const previousFingerprint = Array.isArray(previous?.lastReasons)
        ? previous.lastReasons
            .flatMap((reason: unknown) =>
              reason && typeof reason === "object" && "code" in reason
                ? [String(reason.code)]
                : [],
            )
            .sort()
            .join("|")
        : "";
      const nextFingerprint = entraComplianceReasonFingerprint(item.reasons);

      if (!graphNeeded && !webhookNeeded) {
        // The channels that matter already hold this state. Still refresh
        // diagnostics and the grace clocks, otherwise the preview goes stale.
        if (previous) {
          yield* input.db
            .update(s.entraComplianceDevice)
            .set({
              entraDeviceId: item.device.entraDeviceId?.trim() || null,
              mappingStatus: item.status.mapping.status,
              mappingMethod: item.status.mapping.method,
              nonCompliantSince: item.nonCompliantSince,
              ruleNonCompliantSince: item.ruleNonCompliantSince,
              lastEvaluatedState: item.status.state,
              lastReasons: item.status.reasons,
              lastError: null,
              attempts: 0,
              nextAttemptAt: null,
              updatedAt: now,
            })
            .where(
              and(
                eq(s.entraComplianceDevice.organizationId, input.organizationId),
                eq(s.entraComplianceDevice.deviceId, item.device.id),
              ),
            );

          if (previousFingerprint !== nextFingerprint)
            yield* auditEntraCompliance(input.db, {
              organizationId: input.organizationId,
              action: "entra.compliance_reasons_changed",
              deviceId: item.device.id,
              deviceName: item.device.name,
              state: item.status.reportedState,
              previous: previous.lastState ?? null,
              reasons: item.reasons,
              now,
            });
        }

        skipped++;
        continue;
      }

      changed++;

      const nextAttemptAt = previous?.nextAttemptAt
        ? new Date(previous.nextAttemptAt).getTime()
        : null;

      if (nextAttemptAt !== null && nextAttemptAt > now.getTime()) {
        skipped++;
        continue;
      }

      const outcomes: DeliveryResult[] = [];

      if (graphNeeded)
        outcomes.push(
          yield*
            deliverGraph({
              graph: input.graph,
              azureTenantId,
              device: item.device,
              state: item.status.reportedState,
              duplicateClaim: (claims.get(item.device.entraDeviceId?.trim() ?? "") ?? 0) > 1,
              now,
            }),
        );

      if (webhookNeeded)
        outcomes.push(
          yield*
            deliverWebhook({
              db: input.db,
              organizationId: input.organizationId,
              authSecret: input.authSecret,
              device: item.device,
              platform: item.platform,
              status: item.status,
              reasons: item.reasons,
              mapping: item.mapping,
              now,
            }),
        );

      if (outcomes.length === 0) {
        skipped++;
        continue;
      }

      const successes = outcomes.filter((outcome) => outcome.status === "reported");
      const failures = outcomes.filter((outcome) => outcome.status === "failed");
      const graphSucceeded = successes.some((outcome) => outcome.channel === "graph");
      const webhookSucceeded = successes.some((outcome) => outcome.channel === "webhook");
      const channelStates = {
        ...(graphSucceeded ? { graphState: item.status.reportedState } : {}),
        ...(webhookSucceeded ? { webhookState: item.status.reportedState } : {}),
      };

      // A successful webhook must not hide a failed Graph update: the Graph
      // channel keeps its previous state so the next run retries it.
      if (failures.length > 0) {
        failed++;
        const error = failures
          .map((failure) => failure.channel + ": " + failure.message)
          .join("; ");
        yield* writeDeviceState({
          db: input.db,
          organizationId: input.organizationId,
          deviceId: item.device.id,
          device: item.device,
          previous,
          status: item.status,
          evaluatedState: item.status.state,
          nonCompliantSince: item.nonCompliantSince,
          ruleNonCompliantSince: item.ruleNonCompliantSince,
          ...channelStates,
          now,
          outcome: "failed",
          error,
        });
        yield* auditEntraCompliance(input.db, {
          organizationId: input.organizationId,
          action: "entra.compliance_report_failed",
          deviceId: item.device.id,
          deviceName: item.device.name,
          state: item.status.reportedState,
          previous: previous?.lastState ?? null,
          reasons: item.reasons,
          now,
          error,
        });
      } else if (successes.length > 0) {
        reported++;
        yield* writeDeviceState({
          db: input.db,
          organizationId: input.organizationId,
          deviceId: item.device.id,
          device: item.device,
          previous,
          status: item.status,
          evaluatedState: item.status.state,
          nonCompliantSince: item.nonCompliantSince,
          ruleNonCompliantSince: item.ruleNonCompliantSince,
          ...channelStates,
          now,
          outcome: "reported",
        });
        yield* auditEntraCompliance(input.db, {
          organizationId: input.organizationId,
          action: "entra.compliance_reported",
          deviceId: item.device.id,
          deviceName: item.device.name,
          state: item.status.reportedState,
          previous: previous?.lastState ?? null,
          reasons: item.reasons,
          now,
        });
      } else {
        skipped++;
      }
    }

    const nextSyncAt =
      config.syncIntervalMinutes > 0
        ? new Date(now.getTime() + config.syncIntervalMinutes * 60_000)
        : null;

    yield* input.db
      .update(s.entraComplianceConfig)
      .set({
        lastRunAt: now,
        lockedAt: null,
        lastError: null,
        nextSyncAt,
        lastCounts: {
          evaluated: evaluated.devices.length,
          changed,
          reported,
          failed,
          skipped,
        },
        updatedAt: now,
      })
      .where(eq(s.entraComplianceConfig.organizationId, input.organizationId));

    return {
      status: "ok",
      evaluated: evaluated.devices.length,
      changed,
      reported,
      failed,
      skipped,
    } as const;
  }).pipe(
    Effect.catch((error) =>
      Effect.gen(function* () {
        const message = String(error).slice(0, 2_000);

        yield* input.db
          .update(s.entraComplianceConfig)
          .set({ lockedAt: null, lastError: message, updatedAt: input.now ?? new Date() })
          .where(eq(s.entraComplianceConfig.organizationId, input.organizationId))
          .pipe(Effect.catch(() => Effect.void));

        yield* Effect.logError("Entra compliance reporting failed", {
          organizationId: input.organizationId,
          message,
        });

        return { status: "error", message } as const;
      }),
    ),
  );

export type ScheduledEntraComplianceResult = {
  readonly graphConfigured: boolean;
  readonly due: number;
  readonly succeeded: number;
  readonly failed: number;
  /** Tenants that returned an explicit error; never folded into `disabled`. */
  readonly errored: number;
  readonly disabled: number;
};

/**
 * Scheduled sweep: evaluate tenants whose enabled config is due. A failure for
 * one tenant never aborts the rest, and a tenant without a config row is not
 * selected at all.
 */
export const runScheduledEntraCompliance = (input: {
  readonly db: EnterpriseDb;
  readonly graph?: EntraComplianceGraph;
  readonly authSecret?: string;
  readonly now?: Date;
  readonly concurrency?: number;
}): Effect.Effect<ScheduledEntraComplianceResult, unknown> =>
  Effect.gen(function* () {
    const now = input.now ?? new Date();
    const rows = yield* input.db
      .select()
      .from(s.entraComplianceConfig)
      .where(
        and(
          eq(s.entraComplianceConfig.enabled, true),
          gt(s.entraComplianceConfig.syncIntervalMinutes, 0),
        ),
      )
      .orderBy(asc(s.entraComplianceConfig.organizationId));

    const due = rows.filter((row) => {
      if (!row.nextSyncAt) return true;

      return new Date(row.nextSyncAt).getTime() <= now.getTime();
    });

    const outcomes = yield* Effect.forEach(
      due,
      (row) =>
        syncTenantEntraCompliance({
          db: input.db,
          organizationId: row.organizationId,
          graph: input.graph,
          authSecret: input.authSecret,
          now,
        }).pipe(
          Effect.catch((error) =>
            Effect.succeed({
              status: "error" as const,
              message: String(error),
            }),
          ),
        ),
      { concurrency: Math.max(1, input.concurrency ?? 2) },
    );

    return {
      graphConfigured: input.graph !== undefined,
      due: due.length,
      succeeded: outcomes.filter((outcome) => outcome.status === "ok").length,
      failed: outcomes.filter(
        (outcome) =>
          outcome.status === "error" || (outcome.status === "ok" && outcome.failed > 0),
      ).length,
      errored: outcomes.filter((outcome) => outcome.status === "error").length,
      disabled: outcomes.filter(
        (outcome) =>
          outcome.status === "disabled" ||
          outcome.status === "not_configured" ||
          outcome.status === "locked",
      ).length,
    };
  });
