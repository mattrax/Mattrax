/**
 * Per-device state for catalogue applications.
 *
 * The database stores the vendor target on the application/installer and the
 * actual installed version in device_application. This module joins them (and
 * the last matching install command) for the device page, the application page,
 * the catalogue counts and dynamic-group evaluation.
 */

import { Effect } from "effect";
import { and, desc, eq, gte, inArray, isNotNull } from "drizzle-orm";
import { schema as s } from "@mattrax/enterprise-core";
import type { EnterpriseDb } from "@mattrax/enterprise-core";
import {
  catalogueDeviceStateCounts,
  deriveCatalogueDeviceState,
} from "@mattrax/enterprise-domain";
import type {
  CatalogueDeviceState,
  CatalogueInstallAttempt,
} from "@mattrax/enterprise-domain";
import { assignedApplicationIdsForDevice } from "./applicationAssignments.ts";
import { assignedDeviceIdsForApplication } from "./applicationAssignments.ts";
import { installCommandTargetsApplication } from "./commands.ts";

/** Commands older than this cannot be a useful "last attempt" on the page. */
const ATTEMPT_RETENTION_DAYS = 90;

const DAY_MS = 24 * 60 * 60 * 1_000;

type CatalogueApp = typeof s.application.$inferSelect;
type Installer = typeof s.applicationInstaller.$inferSelect;
type DeviceRow = Pick<
  typeof s.device.$inferSelect,
  "id" | "organizationId" | "name" | "proto" | "applicationsUpdatedAt"
>;

export type LoadCatalogueReleaseStatesInput = {
  readonly organizationId: string;
  /** Limit the result to these applications (the application page passes one). */
  readonly applicationIds?: ReadonlyArray<string>;
  /** Limit the result to one device (the device page). */
  readonly deviceId?: string;
  readonly now?: Date;
};

const primaryInstaller = (installers: ReadonlyArray<Installer>): Installer | undefined =>
  [...installers].sort(
    (left, right) =>
      right.priority - left.priority ||
      right.updatedAt.getTime() - left.updatedAt.getTime() ||
      left.id.localeCompare(right.id),
  )[0];

const iso = (value: Date | null | undefined) => (value ? value.toISOString() : null);

const versionOf = (row: typeof s.deviceApplication.$inferSelect): string | null =>
  row.shortVersion?.trim() || row.version?.trim() || null;

const attemptFrom = (
  row: Pick<
    typeof s.deviceCommand.$inferSelect,
    "status" | "resultStatus" | "resultDetail" | "updatedAt"
  >,
): CatalogueInstallAttempt => ({
  status: row.status,
  resultStatus: row.resultStatus,
  resultDetail: row.resultDetail,
  at: row.updatedAt,
});

const candidateIds = (
  appId: string,
  assignments: ReadonlyMap<string, ReadonlySet<string>>,
  installs: ReadonlyMap<string, ReadonlySet<string>>,
) => new Set([...(assignments.get(appId) ?? []), ...(installs.get(appId) ?? [])]);

/**
 * Load catalogue state rows for one tenant.
 *
 * Candidate devices are the union of current assignments and recorded install
 * provenance. That keeps a device visible after an assignment is withdrawn
 * (the app is still installed) without listing every enrolled device for every
 * title.
 */
export const loadCatalogueReleaseStates = (
  db: Pick<EnterpriseDb, "select">,
  input: LoadCatalogueReleaseStatesInput,
): Effect.Effect<ReadonlyArray<CatalogueDeviceState>, unknown> =>
  Effect.gen(function* () {
    const requested = input.applicationIds;

    if (requested && requested.length === 0) return [];

    const apps: ReadonlyArray<CatalogueApp> = yield* db
      .select()
      .from(s.application)
      .where(
        requested
          ? and(
              eq(s.application.organizationId, input.organizationId),
              isNotNull(s.application.catalogueTitleId),
              inArray(s.application.id, [...requested]),
            )
          : and(
              eq(s.application.organizationId, input.organizationId),
              isNotNull(s.application.catalogueTitleId),
            ),
      );

    if (apps.length === 0) return [];

    const appIds = apps.map((app) => app.id);
    const now = input.now ?? new Date();
    const since = new Date(now.getTime() - ATTEMPT_RETENTION_DAYS * DAY_MS);

    const installers = yield* db
      .select()
      .from(s.applicationInstaller)
      .where(inArray(s.applicationInstaller.applicationId, appIds));
    const installRows = yield* db
      .select()
      .from(s.applicationInstall)
      .where(
        and(
          eq(s.applicationInstall.organizationId, input.organizationId),
          inArray(s.applicationInstall.applicationId, appIds),
          ...(input.deviceId ? [eq(s.applicationInstall.deviceId, input.deviceId)] : []),
        ),
      );

    const installersByApp = new Map<string, Installer[]>();

    for (const installer of installers) {
      const list = installersByApp.get(installer.applicationId) ?? [];
      list.push(installer);
      installersByApp.set(installer.applicationId, list);
    }

    const installs = new Map<string, Set<string>>();

    for (const row of installRows) {
      const set = installs.get(row.applicationId) ?? new Set<string>();
      set.add(row.deviceId);
      installs.set(row.applicationId, set);
    }

    const assignments = new Map<string, Set<string>>();

    if (input.deviceId) {
      const assignedIds = new Set(
        yield* assignedApplicationIdsForDevice(db, {
          organizationId: input.organizationId,
          deviceId: input.deviceId,
        }),
      );

      for (const app of apps)
        if (assignedIds.has(app.id)) assignments.set(app.id, new Set([input.deviceId]));
    } else {
      const assigned = yield* Effect.forEach(
        apps,
        (app) =>
          assignedDeviceIdsForApplication(db, {
            organizationId: input.organizationId,
            applicationId: app.id,
          }).pipe(Effect.map((ids) => [app.id, new Set(ids)] as const)),
        { concurrency: 4 },
      );

      for (const [appId, ids] of assigned) assignments.set(appId, ids);
    }

    const candidates = new Map(
      apps.map((app) => [app.id, candidateIds(app.id, assignments, installs)]),
    );
    const deviceIds = [...new Set([...candidates.values()].flatMap((ids) => [...ids]))];

    if (deviceIds.length === 0) return [];

    const devices = yield* db
      .select({
        id: s.device.id,
        organizationId: s.device.organizationId,
        name: s.device.name,
        proto: s.device.proto,
        applicationsUpdatedAt: s.device.applicationsUpdatedAt,
      })
      .from(s.device)
      .where(
        and(
          eq(s.device.organizationId, input.organizationId),
          inArray(s.device.id, [...deviceIds]),
        ),
      );
    const inventoryRows = yield* db
      .select()
      .from(s.deviceApplication)
      .where(
        and(
          eq(s.deviceApplication.organizationId, input.organizationId),
          inArray(s.deviceApplication.deviceId, [...deviceIds]),
        ),
      );
    const commandRows = yield* db
      .select()
      .from(s.deviceCommand)
      .where(
        and(
          eq(s.deviceCommand.organizationId, input.organizationId),
          inArray(s.deviceCommand.deviceId, [...deviceIds]),
          inArray(s.deviceCommand.requestType, [
            "InstallApplication",
            "InstallEnterpriseApplication",
          ]),
          gte(s.deviceCommand.createdAt, since),
        ),
      )
      .orderBy(desc(s.deviceCommand.createdAt));

    const deviceById = new Map(devices.map((device) => [device.id, device]));
    const inventory = new Map<string, string | null>();

    for (const row of inventoryRows)
      inventory.set(row.deviceId + "\u0000" + row.bundleId, versionOf(row));

    const appTargets = new Map(
      apps.map((app) => {
        const primary = primaryInstaller(installersByApp.get(app.id) ?? []);

        return [
          app.id,
          {
            bundleId: primary?.bundleId?.trim() || app.bundleId?.trim() || null,
            manifestUrl: primary?.manifestUrl?.trim() || app.manifestUrl?.trim() || null,
            storeId: primary?.storeId?.trim() || app.storeId?.trim() || null,
            installerIds: (installersByApp.get(app.id) ?? []).map((installer) => installer.id),
            targetVersion: app.version?.trim() || primary?.version?.trim() || null,
          },
        ] as const;
      }),
    );

    const attempts = new Map<string, CatalogueInstallAttempt>();

    // Commands are newest-first, so the first match per app/device is the last
    // attempt. Matching is the same helper the uninstall guard uses.
    for (const command of commandRows)
      for (const app of apps) {
        const key = app.id + "\u0000" + command.deviceId;

        if (attempts.has(key)) continue;
        if (!candidates.get(app.id)?.has(command.deviceId)) continue;

        const target = appTargets.get(app.id)!;

        if (
          installCommandTargetsApplication(command, {
            bundleId: target.bundleId,
            manifestUrl: target.manifestUrl,
            storeId: target.storeId,
            applicationId: app.id,
            installerIds: target.installerIds,
          })
        )
          attempts.set(key, attemptFrom(command));
      }

    const states: CatalogueDeviceState[] = [];

    for (const app of apps) {
      const target = appTargets.get(app.id)!;

      if (!target.bundleId) continue;

      for (const deviceId of candidates.get(app.id) ?? []) {
        const device: DeviceRow | undefined = deviceById.get(deviceId);

        if (!device) continue;

        const attempt = attempts.get(app.id + "\u0000" + deviceId);
        const derivation = deriveCatalogueDeviceState({
          installedVersion: inventory.get(deviceId + "\u0000" + target.bundleId) ?? null,
          targetVersion: target.targetVersion,
          inventoryReportedAt: device.applicationsUpdatedAt,
          ...(attempt ? { lastAttempt: attempt } : {}),
        });

        states.push({
          applicationId: app.id,
          titleId: app.catalogueTitleId,
          methodId: app.catalogueMethodId,
          applicationName: app.name,
          deviceId,
          deviceName: device.name,
          platform: app.platform,
          bundleId: target.bundleId,
          installedVersion: inventory.get(deviceId + "\u0000" + target.bundleId) ?? null,
          targetVersion: target.targetVersion,
          state: derivation.state,
          behind: derivation.behind,
          inventoryReportedAt: iso(device.applicationsUpdatedAt),
          lastAttemptAt: derivation.lastAttemptAt,
          lastAttemptStatus: derivation.lastAttemptStatus,
          lastAttemptReason: derivation.lastAttemptReason,
        });
      }
    }

    return states.sort(
      (left, right) =>
        left.deviceName.localeCompare(right.deviceName) ||
        left.applicationName.localeCompare(right.applicationName),
    );
  });

/** Group flat state rows into the application-shaped payload the page uses. */
export const groupCatalogueReleaseStates = (
  states: ReadonlyArray<CatalogueDeviceState>,
): ReadonlyArray<{
  readonly applicationId: string;
  readonly titleId: string | null;
  readonly methodId: string | null;
  readonly applicationName: string;
  readonly targetVersion: string | null;
  readonly counts: ReturnType<typeof catalogueDeviceStateCounts>;
  readonly devices: ReadonlyArray<CatalogueDeviceState>;
}> => {
  const byApplication = new Map<string, CatalogueDeviceState[]>();

  for (const state of states) {
    const list = byApplication.get(state.applicationId) ?? [];
    list.push(state);
    byApplication.set(state.applicationId, list);
  }

  return [...byApplication.values()].map((devices) => ({
    applicationId: devices[0]!.applicationId,
    titleId: devices[0]!.titleId,
    methodId: devices[0]!.methodId,
    applicationName: devices[0]!.applicationName,
    targetVersion: devices[0]!.targetVersion,
    counts: catalogueDeviceStateCounts(devices),
    devices: devices.sort((left, right) => left.deviceName.localeCompare(right.deviceName)),
  }));
};
