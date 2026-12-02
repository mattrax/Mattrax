import { Effect } from "effect";
import { and, asc, count, eq, inArray } from "drizzle-orm";
import { deriveDeviceHealth, evaluateDeviceQuery } from "@mattrax/enterprise-domain";
import { loadPatchDeviceStates } from "@mattrax/enterprise-core";
import type { PatchDeviceState } from "@mattrax/enterprise-core";
import type {
  DashboardQueryRequest,
  DashboardQueryResponse,
  DashboardUserFilter,
  DeviceQuery,
} from "@mattrax/enterprise-domain";
import { schema as s } from "../schema.ts";
import type { EnterpriseDb } from "../schema.ts";
import { deviceBucket, platformBucket, softwareBucket, toBuckets } from "../Policy/dashboardQuery.ts";
import {
  loadSoftwareComplianceOrganization,
  loadSoftwareComplianceReport,
} from "../Software/complianceReport.ts";
import type {
  LicenceComplianceStatus,
  SoftwareComplianceReport,
} from "@mattrax/enterprise-domain";

/**
 * Dashboard widget evaluation.
 *
 * Shared by the request path (a dashboard render) and the scheduled report
 * renderer, so a report can never disagree with what the dashboard shows. The
 * evaluator works in application code on one tenant snapshot because derived
 * fields (health, enrollment age, installed apps) are not columns.
 *
 * MySQL can answer an unfiltered `COUNT(*)` directly, so a stat card over the
 * whole fleet skips the snapshot entirely.
 */

/**
 * Accept a Drizzle builder as an Effect.
 *
 * Drizzle's Effect driver returns Effects in production, while the in-memory
 * database used by unit tests exposes the same builders as iterators. Wrapping
 * each builder lets `Effect.all` keep the concurrency without either runtime
 * complaining.
 */
const queryEffect = <A, E, R>(builder: Effect.Effect<A, E, R>): Effect.Effect<A, E, R> =>
  Effect.gen(function* () {
    return yield* builder;
  });

const iso = (date: Date | number | null | undefined) => {
  if (date == null) return new Date(0).toISOString();

  return (date instanceof Date ? date : new Date(date)).toISOString();
};

const titleCase = (value: string) =>
  value.slice(0, 1).toUpperCase() + value.slice(1).replaceAll("_", " ");

/** Health for one device, derived from rows the caller already loaded. */
export const rowDeviceHealth = (
  device: Pick<
    typeof s.device.$inferSelect,
    | "status"
    | "lastSeenAt"
    | "diskTotal"
    | "diskUsed"
    | "proto"
    | "model"
    | "osEdition"
    | "fileVaultEnabled"
    | "batteryHealth"
    | "bitLockerEnabled"
    | "bitLockerStatus"
    | "tpmVersion"
    | "secureBootState"
    | "domainName"
    | "entraDeviceId"
    | "securityUpdatedAt"
    | "endpointSecurityProduct"
    | "endpointSecurityInstalled"
    | "endpointSecurityRunning"
    | "endpointSecuritySignature"
    | "endpointSecurityProductKnown"
    | "endpointSecurityCheckedInAt"
    | "endpointSecurityLastDetectionAt"
    | "endpointSecurityLastDetectionSeverity"
  >,
  declarations: ReadonlyArray<{
    readonly identifier?: string;
    readonly declarationType?: string;
    readonly valid?: string | null;
    readonly active?: boolean;
    readonly reasons?: unknown;
  }>,
  awaitingConfiguration?: boolean | null,
  options: {
    readonly lostModeEnabled?: boolean | null;
    readonly localAccounts?: ReadonlyArray<{
      readonly username: string;
      readonly isAdmin?: boolean | null;
      readonly isManaged?: boolean;
      readonly hasSecureToken?: boolean | null;
    }> | null;
    readonly localAccountHealthEnabled?: boolean;
    readonly now?: Date;
    readonly endpointProtectionRequired?: boolean;
  } = {},
) =>
  deriveDeviceHealth({
    status: device.status,
    awaitingConfiguration: awaitingConfiguration ?? null,
    lastSeenAt: device.lastSeenAt,
    declarations,
    diskTotal: device.diskTotal,
    diskUsed: device.diskUsed,
    proto: device.proto,
    model: device.model,
    osEdition: device.osEdition,
    fileVaultEnabled: device.fileVaultEnabled,
    batteryHealth: device.batteryHealth,
    bitLockerEnabled: device.bitLockerEnabled,
    bitLockerStatus: device.bitLockerStatus,
    tpmVersion: device.tpmVersion,
    secureBootState: device.secureBootState,
    domainName: device.domainName,
    entraDeviceId: device.entraDeviceId,
    windowsSecurityReported: device.securityUpdatedAt != null,
    endpointProtectionRequired: options.endpointProtectionRequired,
    endpointSecurityReportedAt: device.endpointSecurityCheckedInAt,
    endpointSecurityInstalled: device.endpointSecurityInstalled,
    endpointSecurityRunning: device.endpointSecurityRunning,
    endpointSecuritySignature: device.endpointSecuritySignature,
    endpointSecurityProductKnown: device.endpointSecurityProductKnown,
    endpointSecurityProduct: device.endpointSecurityProduct,
    endpointSecurityLastDetectionAt: device.endpointSecurityLastDetectionAt,
    endpointSecurityLastDetectionSeverity: device.endpointSecurityLastDetectionSeverity,
    lostModeEnabled: options.lostModeEnabled ?? null,
    localAccounts: options.localAccounts ?? null,
    localAccountHealthEnabled: options.localAccountHealthEnabled,
    ...(options.now ? { now: options.now } : {}),
  });

export type DeviceDashboardSnapshot = {
  row: typeof s.device.$inferSelect;
  health: ReturnType<typeof rowDeviceHealth>;
  applications: ReadonlyArray<{ bundleId: string; name: string | null }>;
};

type DeviceApplicationRow = typeof s.deviceApplication.$inferSelect;

/**
 * Load every device in a tenant with the derived health and application
 * inventory the shared query evaluator needs.
 */
export const loadDeviceSnapshots = (
  db: EnterpriseDb,
  organizationId: string,
  candidates?: ReadonlyArray<typeof s.device.$inferSelect>,
  options: { readonly includeApplications?: boolean; readonly now?: Date } = {},
): Effect.Effect<DeviceDashboardSnapshot[], unknown> =>
  Effect.gen(function* () {
    const rows = candidates
      ? [...candidates]
      : yield* db
          .select()
          .from(s.device)
          .where(eq(s.device.organizationId, organizationId))
          .orderBy(asc(s.device.name), asc(s.device.id));

    const ids = rows.map((row) => row.id);

    if (ids.length === 0) return [];

    /** Row shape used when the caller asked to skip the application scan. */
    const noApplications: Array<{ deviceId: string; bundleId: string; name: string | null }> = [];

    // Declarations, installed applications and ADE state are independent
    // reads over the same id set; one wave instead of three sequential ones.
    const [declarations, applications, awaiting, localAccounts, organizationRow, securityRow] =
      yield* Effect.all(
        [
          queryEffect(
            db.select().from(s.deviceDeclaration).where(inArray(s.deviceDeclaration.deviceId, ids)),
          ),
          // Count-only device stats do not render rows, so the application
          // inventory scan is skipped unless the query actually references apps.
          options.includeApplications === false
            ? Effect.succeed(noApplications)
            : queryEffect(
                db
                  .select({
                    deviceId: s.deviceApplication.deviceId,
                    bundleId: s.deviceApplication.bundleId,
                    name: s.deviceApplication.name,
                  })
                  .from(s.deviceApplication)
                  .where(
                    and(
                      eq(s.deviceApplication.organizationId, organizationId),
                      inArray(s.deviceApplication.deviceId, ids),
                    ),
                  ),
              ),
          queryEffect(
            db
              .select({
                deviceId: s.deviceApple.deviceId,
                awaitingConfiguration: s.deviceApple.awaitingConfiguration,
                lostModeEnabled: s.deviceApple.lostModeEnabled,
              })
              .from(s.deviceApple)
              .where(inArray(s.deviceApple.deviceId, ids)),
          ),
          queryEffect(
            db
              .select({
                deviceId: s.deviceLocalAccount.deviceId,
                username: s.deviceLocalAccount.username,
                isAdmin: s.deviceLocalAccount.isAdmin,
                isManaged: s.deviceLocalAccount.isManaged,
                hasSecureToken: s.deviceLocalAccount.hasSecureToken,
              })
              .from(s.deviceLocalAccount)
              .where(inArray(s.deviceLocalAccount.deviceId, ids)),
          ),
          queryEffect(
            db
              .select({ localAccountHealthEnabled: s.organization.localAccountHealthEnabled })
              .from(s.organization)
              .where(eq(s.organization.id, organizationId))
              .limit(1),
          ),
          queryEffect(
            db
              .select({ requireEndpointProtection: s.securitySettings.requireEndpointProtection })
              .from(s.securitySettings)
              .where(eq(s.securitySettings.organizationId, organizationId))
              .limit(1),
          ),
        ],
        { concurrency: "unbounded" },
      );

    const awaitingByDevice = new Map(
      awaiting.map((row) => [row.deviceId, row.awaitingConfiguration]),
    );

    const lostModeByDevice = new Map(awaiting.map((row) => [row.deviceId, row.lostModeEnabled]));

    const localAccountsByDevice = new Map<
      string,
      Array<{
        username: string;
        isAdmin: boolean | null;
        isManaged: boolean;
        hasSecureToken: boolean | null;
      }>
    >();

    for (const account of localAccounts) {
      const list = localAccountsByDevice.get(account.deviceId) ?? [];
      list.push(account);
      localAccountsByDevice.set(account.deviceId, list);
    }

    const declarationsByDevice = new Map<string, Array<(typeof declarations)[number]>>();

    for (const declaration of declarations) {
      const list = declarationsByDevice.get(declaration.deviceId) ?? [];
      list.push(declaration);
      declarationsByDevice.set(declaration.deviceId, list);
    }

    const applicationsByDevice = new Map<
      string,
      Array<{ bundleId: string; name: string | null }>
    >();

    for (const application of applications) {
      const list = applicationsByDevice.get(application.deviceId) ?? [];
      list.push({ bundleId: application.bundleId, name: application.name });
      applicationsByDevice.set(application.deviceId, list);
    }

    return rows.map((row) => ({
      row,
      health: rowDeviceHealth(
        row,
        declarationsByDevice.get(row.id) ?? [],
        awaitingByDevice.get(row.id) ?? null,
        {
          lostModeEnabled: lostModeByDevice.get(row.id) ?? null,
          localAccounts: localAccountsByDevice.get(row.id) ?? null,
          localAccountHealthEnabled: organizationRow[0]?.localAccountHealthEnabled,
          ...(options.now ? { now: options.now } : {}),
          endpointProtectionRequired: securityRow[0]?.requireEndpointProtection ?? false,
        },
      ),
      applications: applicationsByDevice.get(row.id) ?? [],
    }));
  });

const groupBucketOrder = (groupBy: string | undefined): ReadonlyArray<string> | undefined => {
  switch (groupBy) {
    case "health":
      return ["Healthy", "Attention", "Missing", "Critical", "Unknown"];
    case "platform":
      return ["Apple", "Apple Watch", "Windows", "Android", "Unknown"];
    case "status":
      return ["Active", "Disabled"];
    case "source":
      return ["Entra", "Scim", "Manual"];
    default:
      return undefined;
  }
};

export const deviceQueryNeedsApplications = (query: DeviceQuery): boolean =>
  (query.all ?? [])
    .concat(query.any ?? [], query.none ?? [])
    .some((condition) => condition.field === "application");

const isUnfilteredDeviceQuery = (query: DeviceQuery): boolean =>
  (query.all?.length ?? 0) === 0 &&
  (query.any?.length ?? 0) === 0 &&
  (query.none?.length ?? 0) === 0;

/** A stat card renders only `total`. */
const dashboardCountOnly = (payload: DashboardQueryRequest): boolean =>
  payload.countOnly === true && !payload.groupBy;

const needsDeviceSnapshot = (payload: DashboardQueryRequest): boolean =>
  payload.dataset !== "users" &&
  payload.dataset !== "usage" &&
  (payload.dataset === "software" ||
    payload.dataset === "patch" ||
    !(dashboardCountOnly(payload) && isUnfilteredDeviceQuery(payload.query)));

const needsPatchStates = (payloads: ReadonlyArray<DashboardQueryRequest>): boolean =>
  payloads.some((payload) => payload.dataset === "patch");

const needsApplicationInventory = (payload: DashboardQueryRequest): boolean =>
  payload.dataset === "devices" && deviceQueryNeedsApplications(payload.query);

const matchingSnapshots = (
  snapshots: ReadonlyArray<DeviceDashboardSnapshot>,
  payload: DashboardQueryRequest,
  timestamp: Date,
) =>
  snapshots.filter((snapshot) =>
    evaluateDeviceQuery(
      payload.query,
      {
        ...snapshot.row,
        health: snapshot.health,
        applications: snapshot.applications,
      },
      { now: timestamp },
    ),
  );

const projectDeviceDashboardQuery = (
  payload: DashboardQueryRequest,
  matches: ReadonlyArray<DeviceDashboardSnapshot>,
  timestamp: Date,
) => {
  const limit = Math.min(Math.max(Math.trunc(Number(payload.limit ?? 100)) || 100, 1), 500);

  if (dashboardCountOnly(payload)) return { total: matches.length, buckets: [], rows: [] };

  const buckets = payload.groupBy
    ? toBuckets(
        matches.map((snapshot) =>
          deviceBucket(snapshot.row, payload.groupBy!, snapshot.health, timestamp),
        ),
        groupBucketOrder(payload.groupBy),
      )
    : [];

  return {
    total: matches.length,
    buckets,
    rows: matches.slice(0, limit).map((snapshot) => ({
      id: snapshot.row.id,
      name: snapshot.row.name,
      platform: snapshot.row.proto,
      osVersion: snapshot.row.osVersion,
      model: snapshot.row.model,
      serial: snapshot.row.serial,
      status: snapshot.row.status,
      health: snapshot.health.level,
      lastSeenAt: iso(snapshot.row.lastSeenAt),
      enrolledAt: iso(snapshot.row.enrolledAt),
    })),
  };
};

/**
 * One installed-application read for every software widget in a batch.
 *
 * Software widgets bucket the same rows by bundle id, so loading them once
 * avoids one whole-fleet inventory scan per widget.
 */
const loadApplicationsByDevice = (
  db: EnterpriseDb,
  organizationId: string,
  deviceIds: ReadonlyArray<string>,
) =>
  Effect.gen(function* () {
    const byDevice = new Map<string, DeviceApplicationRow[]>();

    if (deviceIds.length === 0) return byDevice;

    const rows = yield* db
      .select()
      .from(s.deviceApplication)
      .where(
        and(
          eq(s.deviceApplication.organizationId, organizationId),
          inArray(s.deviceApplication.deviceId, [...deviceIds]),
        ),
      );

    for (const row of rows) {
      const list = byDevice.get(row.deviceId);

      if (list) list.push(row);
      else byDevice.set(row.deviceId, [row]);
    }

    return byDevice;
  });

const projectSoftwareDashboardQuery = (
  db: EnterpriseDb,
  organizationId: string,
  payload: DashboardQueryRequest,
  matches: ReadonlyArray<DeviceDashboardSnapshot>,
  sharedApplications?: ReadonlyMap<string, ReadonlyArray<DeviceApplicationRow>>,
): Effect.Effect<DashboardQueryResponse, unknown> =>
  Effect.gen(function* () {
    const limit = Math.min(Math.max(Math.trunc(Number(payload.limit ?? 100)) || 100, 1), 500);
    const matchingIds = matches.map((snapshot) => snapshot.row.id);

    const applications = sharedApplications
      ? matchingIds.flatMap((id) => sharedApplications.get(id) ?? [])
      : matchingIds.length
        ? yield* db
            .select()
            .from(s.deviceApplication)
            .where(
              and(
                eq(s.deviceApplication.organizationId, organizationId),
                inArray(s.deviceApplication.deviceId, matchingIds),
              ),
            )
        : [];

    type SoftwareGroup = {
      bundleId: string;
      name: string | null;
      version: string | null;
      isManaged: boolean;
      hasUpdateAvailable: boolean;
      devices: Set<string>;
    };

    const groups = new Map<string, SoftwareGroup>();

    for (const application of applications) {
      const group = groups.get(application.bundleId) ?? {
        bundleId: application.bundleId,
        name: application.name,
        version: application.version,
        isManaged: false,
        hasUpdateAvailable: false,
        devices: new Set<string>(),
      };

      group.name ??= application.name;
      group.version ??= application.version;
      group.isManaged ||= application.isManaged;
      group.hasUpdateAvailable ||= application.hasUpdateAvailable;
      group.devices.add(application.deviceId);
      groups.set(application.bundleId, group);
    }

    const software = [...groups.values()].sort((left, right) =>
      (left.name ?? left.bundleId).localeCompare(right.name ?? right.bundleId),
    );

    const buckets = payload.groupBy
      ? toBuckets(
          software.map((application) =>
            payload.groupBy === "name"
              ? (application.name ?? application.bundleId)
              : softwareBucket(application, payload.groupBy!),
          ),
          payload.groupBy === "managed"
            ? ["Managed", "Unmanaged"]
            : payload.groupBy === "updates" || payload.groupBy === "hasUpdate"
              ? ["Update available", "Up to date"]
              : undefined,
        )
      : [];

    return {
      total: software.length,
      buckets,
      rows: software.slice(0, limit).map((application) => ({
        id: application.bundleId,
        name: application.name ?? application.bundleId,
        bundleId: application.bundleId,
        version: application.version,
        managed: application.isManaged,
        deviceCount: application.devices.size,
      })),
    };
  });

const patchPlatformLabel = (value: string): string => {
  if (value === "apple") return "Apple";
  if (value === "win") return "Windows";
  if (value === "android") return "Android";

  return value;
};

const PATCH_STATE_LABELS = {
  current: "Up to date",
  "update-available": "Update available",
  "below-minimum": "Below minimum",
  unknown: "Unknown",
  "not-installed": "Not installed",
} as const;

const PATCH_STATE_ORDER = [
  "Below minimum",
  "Update available",
  "Unknown",
  "Not installed",
  "Up to date",
];

const patchStateLabel = (state: PatchDeviceState["state"]): string => PATCH_STATE_LABELS[state];

/**
 * Patch compliance projection.
 *
 * Counts come from the shared patch read model, so the dashboard, scheduled
 * reports and dynamic groups agree with the patch policy page. Rows are one
 * title/state bucket ordered by severity, which answers both "how many devices
 * are in each state" (buckets and the stat total) and "which titles are most
 * behind" (the table).
 */
const projectPatchDashboardQuery = (
  payload: DashboardQueryRequest,
  matches: ReadonlyArray<DeviceDashboardSnapshot>,
  states: ReadonlyArray<PatchDeviceState>,
): DashboardQueryResponse => {
  const matchingIds = new Set(matches.map((snapshot) => snapshot.row.id));
  const scoped = states.filter((state) => matchingIds.has(state.deviceId));
  const limit = Math.min(Math.max(Math.trunc(Number(payload.limit ?? 100)) || 100, 1), 500);
  const buckets = payload.groupBy
    ? toBuckets(
        payload.groupBy === "application" || payload.groupBy === "name"
          ? scoped.map((state) => state.applicationName)
          : payload.groupBy === "policy"
            ? scoped.map((state) => state.policyName)
            : payload.groupBy === "platform"
              ? scoped.map((state) => patchPlatformLabel(state.platform))
              : payload.groupBy === "device"
                ? scoped.map(
                    (state) =>
                      matches.find((snapshot) => snapshot.row.id === state.deviceId)?.row.name ??
                      state.deviceId,
                  )
                : scoped.map((state) => patchStateLabel(state.state)),
        payload.groupBy === "state" || payload.groupBy === "patchState"
          ? PATCH_STATE_ORDER
          : undefined,
      )
    : toBuckets(
        scoped.map((state) => patchStateLabel(state.state)),
        PATCH_STATE_ORDER,
      );

  if (dashboardCountOnly(payload)) return { total: scoped.length, buckets: [], rows: [] };

  const groups = new Map<
    string,
    {
      id: string;
      name: string;
      bundleId: string;
      version: string | null;
      status: string;
      state: PatchDeviceState["state"];
      devices: Set<string>;
    }
  >();

  for (const state of scoped) {
    const key = state.applicationId + ":" + state.state;
    const group = groups.get(key) ?? {
      id: key,
      name: state.applicationName,
      bundleId: state.bundleId,
      version: state.targetVersion,
      status: patchStateLabel(state.state),
      state: state.state,
      devices: new Set<string>(),
    };

    group.devices.add(state.deviceId);
    groups.set(key, group);
  }

  const severity = new Map(PATCH_STATE_ORDER.map((label, index) => [label, index]));
  const rows = [...groups.values()]
    .sort(
      (left, right) =>
        (severity.get(left.status) ?? 99) - (severity.get(right.status) ?? 99) ||
        right.devices.size - left.devices.size ||
        left.name.localeCompare(right.name),
    )
    .slice(0, limit)
    .map((group) => ({
      id: group.id,
      name: group.name,
      bundleId: group.bundleId ?? undefined,
      version: group.version,
      status: group.status,
      deviceCount: group.devices.size,
    }));

  return { total: scoped.length, buckets, rows };
};

const LICENCE_STATUS_LABELS = {
  compliant: "Compliant",
  "over-allocated": "Over-allocated",
  unused: "Unused",
  unknown: "Unknown",
} satisfies Record<LicenceComplianceStatus, string>;

const licenceStatusLabel = (status: LicenceComplianceStatus) => LICENCE_STATUS_LABELS[status];

const USAGE_STATUS_ORDER = ["Compliant", "Over-allocated", "Unused", "Unknown"];

/**
 * Project the usage and licence compliance report into dashboard rows.
 *
 * Rows are applications (top by reported foreground time) with the licence
 * that matches them, plus licence-only titles that have no installed app, so
 * an unused entitlement is visible too. A status filter makes a dedicated
 * "over-allocated" or "unused" widget cheap without another dataset.
 */
const projectUsageDashboardQuery = (
  report: SoftwareComplianceReport,
  payload: DashboardQueryRequest,
  limit: number,
) => {
  const licenceById = new Map(report.licences.map((licence) => [licence.id, licence] as const));
  const matchedLicenceIds = new Set<string>();
  const statusFilter = payload.licenceStatus;

  type UsageRow = {
    id: string;
    name: string;
    platform: string | null;
    bundleId: string | null;
    deviceCount: number;
    usageSeconds: number;
    usedLast30Days: number;
    usedLast90Days: number;
    lastUsedAt: string | null;
    licenceStatus: LicenceComplianceStatus;
    seatsOwned: number | null;
    seatsAvailable: number | null;
    renewalAt: string | null;
    usageReported: boolean;
  };

  const rows: UsageRow[] = [];

  for (const application of report.applications) {
    if (application.licence) matchedLicenceIds.add(application.licence.id);
    if (statusFilter && application.licence?.status !== statusFilter) continue;

    const licence = application.licence ? licenceById.get(application.licence.id) : undefined;

    rows.push({
      id: (application.platform ?? "unknown") + ":" + application.applicationId,
      name: application.name ?? application.applicationId,
      platform: application.platform,
      bundleId: application.applicationId,
      deviceCount: application.installedDevices,
      usageSeconds: application.activeSeconds,
      usedLast30Days: application.usedLast30Days,
      usedLast90Days: application.usedLast90Days,
      lastUsedAt: application.lastUsedAt,
      licenceStatus: application.licence?.status ?? "unknown",
      seatsOwned: licence?.seatsOwned ?? null,
      seatsAvailable: licence?.seatsAvailable ?? null,
      renewalAt: licence?.renewalAt ?? null,
      usageReported: application.usageReported,
    });
  }

  // A licence for a title that is not installed still matters: it may be a
  // renewal that can be dropped, or an entitlement nobody uses.
  for (const licence of report.licences) {
    if (matchedLicenceIds.has(licence.id)) continue;
    if (statusFilter && licence.status !== statusFilter) continue;

    rows.push({
      id: "licence:" + licence.id,
      name: licence.name,
      platform: licence.platform,
      bundleId: licence.identifier,
      deviceCount: licence.installedDevices,
      usageSeconds: 0,
      usedLast30Days: licence.usedLast30Days,
      usedLast90Days: licence.usedLast90Days,
      lastUsedAt: licence.lastUsedAt,
      licenceStatus: licence.status,
      seatsOwned: licence.seatsOwned,
      seatsAvailable: licence.seatsAvailable,
      renewalAt: licence.renewalAt,
      usageReported: licence.usageReported,
    });
  }

  rows.sort(
    (left, right) =>
      right.usageSeconds - left.usageSeconds ||
      right.deviceCount - left.deviceCount ||
      left.name.localeCompare(right.name),
  );

  const bucketLabel = (row: UsageRow) => {
    switch (payload.groupBy) {
      case "licenceStatus":
      case "status":
        return licenceStatusLabel(row.licenceStatus);
      case "platform":
        return platformBucket(row.platform);
      case "renewal":
        return row.renewalAt ? "Renewal set" : "No renewal date";
      default:
        return row.name;
    }
  };

  const buckets = payload.groupBy
    ? toBuckets(
        rows.map(bucketLabel),
        payload.groupBy === "licenceStatus" || payload.groupBy === "status"
          ? USAGE_STATUS_ORDER
          : payload.groupBy === "platform"
            ? ["Apple", "Windows", "Android", "Unknown"]
            : undefined,
      )
    : [];

  return {
    total: rows.length,
    buckets,
    rows: rows.slice(0, limit).map((row) => ({ ...row })),
  };
};

type DashboardUserRow = typeof s.user.$inferSelect;

/**
 * One tenant-directory read for every user widget in a batch.
 *
 * A dashboard can hold up to 24 widgets, and each user widget used to select
 * and filter the full directory independently. The rows are read once here and
 * shared, matching how device widgets already share a snapshot.
 */
const loadUserDirectory = (
  db: EnterpriseDb,
  organizationId: string,
): Effect.Effect<DashboardUserRow[], unknown> =>
  db
    .select()
    .from(s.user)
    .where(eq(s.user.organizationId, organizationId))
    .orderBy(asc(s.user.name), asc(s.user.id));

const userBucket = (
  user: { readonly disabled: boolean; readonly source: string },
  dimension: string,
): string => {
  switch (dimension) {
    case "status":
      return user.disabled ? "Disabled" : "Active";
    case "source":
      return titleCase(user.source);
    default:
      return "Unknown";
  }
};

const userMatches = (
  user: { readonly disabled: boolean; readonly source: string },
  filter: DashboardUserFilter | undefined,
) => {
  if (!filter) return true;

  if (filter.status === "active" && user.disabled) return false;

  if (filter.status === "disabled" && !user.disabled) return false;

  if (filter.source && user.source !== filter.source) return false;

  return true;
};

/**
 * User inventory.
 *
 * This is the tenant directory (`user`), not account memberships: it answers
 * "who is in the org and are they active?" and is the same list the Users page
 * shows. A report therefore includes disabled people, which is what makes the
 * active/inactive split meaningful.
 */
const projectUserDashboardQuery = (
  payload: DashboardQueryRequest,
  rows: ReadonlyArray<DashboardUserRow>,
): DashboardQueryResponse => {
  const matches = rows.filter((row) => userMatches(row, payload.userFilter));

  if (dashboardCountOnly(payload)) return { total: matches.length, buckets: [], rows: [] };

  const buckets = payload.groupBy
    ? toBuckets(
        matches.map((row) => userBucket(row, payload.groupBy!)),
        groupBucketOrder(payload.groupBy),
      )
    : [];

  const limit = Math.min(Math.max(Math.trunc(Number(payload.limit ?? 100)) || 100, 1), 500);

  return {
    total: matches.length,
    buckets,
    rows: matches.slice(0, limit).map((row) => ({
      id: row.id,
      name: row.name,
      email: row.email,
      status: row.disabled ? "Disabled" : "Active",
      source: titleCase(row.source),
    })),
  };
};

/**
 * Stable identity for one widget payload.
 *
 * Object key order is not significant in a query, so the key sorts keys before
 * serialising. Two widgets that ask the same question therefore share one
 * evaluation even when their config was saved in a different order.
 */
const dashboardPayloadKey = (value: unknown): string => {
  if (Array.isArray(value)) return `[${value.map(dashboardPayloadKey).join(",")}]`;

  if (value !== null && typeof value === "object")
    return `{${Object.entries(value)
      .filter(([, entry]) => entry !== undefined)
      .sort(([left], [right]) => left.localeCompare(right))
      .map(([key, entry]) => `${JSON.stringify(key)}:${dashboardPayloadKey(entry)}`)
      .join(",")}}`;

  return JSON.stringify(value) ?? "null";
};

const evaluateDashboardQuery = (
  db: EnterpriseDb,
  organizationId: string,
  payload: DashboardQueryRequest,
  snapshots: ReadonlyArray<DeviceDashboardSnapshot> | null,
  timestamp: Date,
  shared?: {
    readonly applications?: ReadonlyMap<string, ReadonlyArray<DeviceApplicationRow>>;
    readonly users?: ReadonlyArray<DashboardUserRow>;
    readonly patchStates?: ReadonlyArray<PatchDeviceState>;
    /** Loaded once per batch for every usage widget. */
    readonly usageReport?: SoftwareComplianceReport;
  },
): Effect.Effect<DashboardQueryResponse, unknown> =>
  Effect.gen(function* () {
    if (payload.dataset === "users")
      return projectUserDashboardQuery(
        payload,
        shared?.users ?? (yield* loadUserDirectory(db, organizationId)),
      );

    if (payload.dataset === "patch") {
      const matches = matchingSnapshots(snapshots ?? [], payload, timestamp);

      return projectPatchDashboardQuery(
        payload,
        matches,
        shared?.patchStates ?? (yield* loadPatchDeviceStates(db, organizationId)),
      );
    }

    // Permission-gated by the caller: without applications.read the report is
    // never loaded and the widget shows its empty state without leaking data.
    if (payload.dataset === "usage") {
      if (!shared?.usageReport) return { total: 0, buckets: [], rows: [] };

      const limit = Math.min(Math.max(Math.trunc(Number(payload.limit ?? 100)) || 100, 1), 500);

      return projectUsageDashboardQuery(shared.usageReport, payload, limit);
    }

    if (
      payload.dataset === "devices" &&
      snapshots === null &&
      dashboardCountOnly(payload) &&
      isUnfilteredDeviceQuery(payload.query)
    ) {
      const [row] = yield* db
        .select({ value: count() })
        .from(s.device)
        .where(eq(s.device.organizationId, organizationId));

      return { total: Number(row?.value ?? 0), buckets: [], rows: [] };
    }

    const matches = matchingSnapshots(snapshots ?? [], payload, timestamp);

    return payload.dataset === "devices"
      ? projectDeviceDashboardQuery(payload, matches, timestamp)
      : yield* projectSoftwareDashboardQuery(
          db,
          organizationId,
          payload,
          matches,
          shared?.applications,
        );
  });

const loadUsageReport = (db: EnterpriseDb, organizationId: string, at: Date) =>
  Effect.gen(function* () {
    const organization = yield* loadSoftwareComplianceOrganization(db, organizationId);

    return yield* loadSoftwareComplianceReport(db, organization, at);
  });

export const runDashboardQuery = (
  db: EnterpriseDb,
  organizationId: string,
  payload: DashboardQueryRequest,
  /**
   * False when the caller lacks `applications.read`. Usage is then evaluated
   * as an empty result rather than being silently omitted from the response.
   */
  canReadUsage = true,
): Effect.Effect<DashboardQueryResponse, unknown> =>
  Effect.gen(function* () {
    const timestamp = new Date();

    const snapshots = needsDeviceSnapshot(payload)
      ? yield* loadDeviceSnapshots(db, organizationId, undefined, {
          includeApplications: needsApplicationInventory(payload),
        })
      : null;
    const patchStates =
      payload.dataset === "patch" ? yield* loadPatchDeviceStates(db, organizationId) : undefined;

    const usageReport =
      payload.dataset === "usage" && canReadUsage
        ? yield* loadUsageReport(db, organizationId, timestamp)
        : undefined;

    return yield* evaluateDashboardQuery(db, organizationId, payload, snapshots, timestamp, {
      patchStates,
      usageReport,
    });
  });

/**
 * Evaluate a dashboard's widgets against one tenant snapshot.
 *
 * The batch endpoint and scheduled reports use this so every widget shares one
 * fleet read; the overview endpoint goes further and shares that same snapshot
 * with its health and software rollups. Only unfiltered stat cards still need
 * their own `COUNT(*)`.
 */
export const runDashboardQueryBatch = (
  db: EnterpriseDb,
  organizationId: string,
  payloads: ReadonlyArray<DashboardQueryRequest>,
  /**
   * A caller that already loaded the tenant snapshot may share it here. The
   * overview endpoint derives the health summary and every widget from one
   * read, so the batch must not load the fleet a second time. Pass `null` only
   * when no widget needs devices.
   */
  sharedSnapshot?: ReadonlyArray<DeviceDashboardSnapshot> | null,
  /** Forwarded to {@link runDashboardQuery}; reports default to permitted. */
  canReadUsage = true,
): Effect.Effect<{ results: DashboardQueryResponse[] }, unknown> =>
  Effect.gen(function* () {
    if (payloads.length === 0) return { results: [] };

    const timestamp = new Date();

    // The device snapshot, user directory and usage report are independent;
    // one wave so a mixed dashboard does not serialise them.
    const [snapshots, sharedUsers, usageReport] = yield* Effect.all(
      [
        sharedSnapshot !== undefined &&
        (sharedSnapshot !== null || !payloads.some(needsDeviceSnapshot))
          ? Effect.succeed(sharedSnapshot)
          : payloads.some(needsDeviceSnapshot)
            ? queryEffect(
                loadDeviceSnapshots(db, organizationId, undefined, {
                  includeApplications: payloads.some(needsApplicationInventory),
                }),
              )
            : Effect.succeed(null),
        // Every user widget would otherwise select the same full directory.
        // One read for the batch keeps a 24-widget dashboard at one scan.
        payloads.some((payload) => payload.dataset === "users")
          ? queryEffect(loadUserDirectory(db, organizationId))
          : Effect.succeed(undefined),
        // Several usage widgets ask about the same report; read it once.
        canReadUsage && payloads.some((payload) => payload.dataset === "usage")
          ? loadUsageReport(db, organizationId, timestamp)
          : Effect.succeed(undefined),
      ],
      { concurrency: "unbounded" },
    );

    // Several software widgets bucket the same inventory, so read it once.
    const sharedApplications =
      snapshots && payloads.filter((payload) => payload.dataset === "software").length > 1
        ? yield* loadApplicationsByDevice(
            db,
            organizationId,
            snapshots.map((snapshot) => snapshot.row.id),
          )
        : undefined;

    // Patch widgets share one compliance read, just like software widgets
    // share one inventory read.
    const sharedPatchStates = needsPatchStates(payloads)
      ? yield* loadPatchDeviceStates(db, organizationId)
      : undefined;

    // Duplicate payloads (the same chart repeated) are evaluated once and the
    // result is shared, so the batch costs unique queries rather than widgets.
    const keys = payloads.map(dashboardPayloadKey);
    const uniqueKeys = [...new Set(keys)];
    const uniquePayloads = uniqueKeys.map((key) => payloads[keys.indexOf(key)]!);

    const results = yield* Effect.all(
      uniquePayloads.map((payload) =>
        evaluateDashboardQuery(db, organizationId, payload, snapshots, timestamp, {
          applications: sharedApplications,
          users: sharedUsers,
          patchStates: sharedPatchStates,
          usageReport,
        }),
      ),
      { concurrency: "unbounded" },
    );

    const byKey = new Map(uniqueKeys.map((key, index) => [key, results[index]!] as const));

    return { results: keys.map((key) => byKey.get(key)!) };
  });
