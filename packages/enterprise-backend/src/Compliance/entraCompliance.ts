import { Effect } from "effect";
import { and, asc, eq, gt, isNull, lt, or } from "drizzle-orm";
import {
  DEFAULT_ENTRA_COMPLIANCE_CONFIG,
  applyEntraComplianceGrace,
  buildEntraComplianceReport,
  deriveEntraCompliance,
  entraComplianceStateChanged,
  mergeEntraComplianceConfig,
  osPolicyRuleFromRow,
  deriveOsCompliance,
} from "@mattrax/enterprise-domain";
import type {
  EntraComplianceConfig,
  EntraComplianceDeviceStatus,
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
import { systemAuditId, systemAuditValues } from "@mattrax/mdm-core";
import { schema as s } from "../schema.ts";
import type { EnterpriseDb, EnterpriseDevice } from "../schema.ts";
import { loadDeviceSnapshots } from "../Dashboard/dashboardQuery.ts";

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

  return {
    enabled: row.enabled,
    platforms,
    compliantHealthLevels: healthLevels as EntraComplianceConfig["compliantHealthLevels"],
    includeOsPolicy: row.includeOsPolicy,
    unknownIsNonCompliant: row.unknownIsNonCompliant,
    gracePeriodMinutes: row.gracePeriodMinutes,
    reportWebhook: row.reportWebhook,
    reportWindowsGraph: row.reportWindowsGraph,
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

    return { row: rows[0] ?? null, config: configFromRow(rows[0]) };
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
          reportWebhook: config.reportWebhook,
          reportWindowsGraph: config.reportWindowsGraph,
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
        reportWebhook: config.reportWebhook,
        reportWindowsGraph: config.reportWindowsGraph,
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
): Effect.Effect<ReadonlyMap<string, DeviceStateRow>, unknown> =>
  Effect.map(
    queryEffect(
      db
        .select()
        .from(s.entraComplianceDevice)
        .where(eq(s.entraComplianceDevice.organizationId, organizationId)),
    ),
    (rows) => new Map(rows.map((row) => [row.deviceId, row] as const)),
  );

type EvaluatedDevice = {
  readonly device: EnterpriseDevice;
  readonly status: EntraComplianceDeviceStatus;
  readonly platform: EntraCompliancePlatform;
  readonly reasons: ReturnType<typeof deriveEntraCompliance>["reasons"];
  readonly mapping: ReturnType<typeof deriveEntraCompliance>["mapping"];
};

const evaluateTenantDevices = (input: {
  readonly db: EnterpriseDb;
  readonly organizationId: string;
  readonly config: EntraComplianceConfig;
  readonly now: Date;
}): Effect.Effect<ReadonlyArray<EvaluatedDevice>, unknown> =>
  Effect.gen(function* () {
    const [snapshots, rules, stateByDevice] = yield* Effect.all(
      [
        loadDeviceSnapshots(input.db, input.organizationId, undefined, {
          includeApplications: false,
          now: input.now,
        }),
        loadOsPolicyRules(input.db, input.organizationId),
        loadDeviceState(input.db, input.organizationId),
      ],
      { concurrency: "unbounded" },
    );

    return snapshots.flatMap((snapshot) => {
      const row = snapshot.row;
      const osCompliance = deriveOsCompliance(
        {
          proto: row.proto,
          osVersion: row.osVersion,
          osEdition: row.osEdition,
          model: row.model,
          osUpdateInstallState: row.osUpdateInstallState,
          osUpdatePendingVersion: row.osUpdatePendingVersion,
        },
        rules,
        null,
      );
      const result = deriveEntraCompliance({
        device: row,
        health: snapshot.health,
        osCompliance,
        config: input.config,
      });

      if (!result.platform) return [];

      const previous = stateByDevice.get(row.id);
      const grace = applyEntraComplianceGrace({
        state: result.state,
        nonCompliantSince: previous?.nonCompliantSince ?? null,
        now: input.now,
        gracePeriodMinutes: input.config.gracePeriodMinutes,
      });

      return [
        {
          device: row,
          platform: result.platform,
          reasons: result.reasons,
          mapping: result.mapping,
          status: {
            deviceId: row.id,
            name: row.name,
            platform: result.platform,
            state: result.state,
            reportedState: grace.state,
            reasons: result.reasons,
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
            nextAttemptAt: previous?.nextAttemptAt
              ? new Date(previous.nextAttemptAt).toISOString()
              : null,
          } satisfies EntraComplianceDeviceStatus,
        },
      ];
    });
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
}): Effect.Effect<EntraCompliancePreview, unknown> =>
  Effect.gen(function* () {
    const now = input.now ?? new Date();
    const limit = Math.max(1, Math.min(input.limit ?? 200, 10_000));
    const { config } = yield* loadEntraComplianceConfig(input.db, input.organizationId);
    const evaluated = yield* evaluateTenantDevices({
      db: input.db,
      organizationId: input.organizationId,
      config,
      now,
    });
    const devices = evaluated
      .map((item) => item.status)
      .sort((left, right) => left.name.localeCompare(right.name));

    return {
      generatedAt: now.toISOString(),
      truncated: devices.length > limit,
      devices: devices.slice(0, limit),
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
  readonly now: Date;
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
      lastAttemptedAt: input.now,
      lastError:
        input.outcome === "failed" ? (input.error ?? "Delivery failed.").slice(0, 2_000) : null,
      attempts,
      nextAttemptAt,
      updatedAt: input.now,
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

    for (const item of evaluated) {
      const entraDeviceId = item.device.entraDeviceId?.trim();

      if (entraDeviceId) claims.set(entraDeviceId, (claims.get(entraDeviceId) ?? 0) + 1);
    }

    for (const item of evaluated) {
      const previous = stateByDevice.get(item.device.id);
      const isTransition = entraComplianceStateChanged(
        previous?.lastState ?? null,
        item.status.reportedState,
      );

      // A device that has not changed does not need another Graph/webhook
      // push. An explicit failure leaves lastState at the last success, so the
      // next run still sees a transition.
      if (!isTransition) {
        // The state Entra holds already matches, so no push is due. Still
        // refresh diagnostics and any grace clock, otherwise the preview shows
        // stale reasons and a recovered device keeps an old grace start.
        if (previous) {
          const clearGrace =
            previous.nonCompliantSince != null && item.status.state !== "non-compliant";

          yield* input.db
            .update(s.entraComplianceDevice)
            .set({
              entraDeviceId: item.device.entraDeviceId?.trim() || null,
              mappingStatus: item.status.mapping.status,
              mappingMethod: item.status.mapping.method,
              nonCompliantSince: clearGrace
                ? null
                : (previous.nonCompliantSince ??
                  (item.status.state === "non-compliant" ? now : null)),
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

      if (
        item.platform === "windows" &&
        config.reportWindowsGraph &&
        (item.status.reportedState === "compliant" || item.status.reportedState === "non-compliant")
      )
        outcomes.push(
          yield* deliverGraph({
            graph: input.graph,
            azureTenantId,
            device: item.device,
            state: item.status.reportedState,
            duplicateClaim:
              (claims.get(item.device.entraDeviceId?.trim() ?? "") ?? 0) > 1,
            now,
          }),
        );

      if (config.reportWebhook)
        outcomes.push(
          yield* deliverWebhook({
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

      // Every enabled channel is part of the transition. A successful webhook
      // must not hide a failed Graph update, or lastState would advance and the
      // device would never be retried.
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
          nonCompliantSince:
            previous?.nonCompliantSince ?? (item.status.state === "non-compliant" ? now : null),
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
          nonCompliantSince:
            previous?.nonCompliantSince ?? (item.status.state === "non-compliant" ? now : null),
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
          evaluated: evaluated.length,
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
      evaluated: evaluated.length,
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
              status: "disabled" as const,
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
      failed: outcomes.filter((outcome) => outcome.status === "ok" && outcome.failed > 0).length,
      disabled: outcomes.filter((outcome) => outcome.status !== "ok").length,
    };
  });
