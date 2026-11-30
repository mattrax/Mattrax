import { Effect, Predicate } from "effect";
import { describeAppleError } from "./appleBusinessManager.js";
import {
  makeVppClient,
  openVppToken,
  parseVppTokenUpload,
  sealVppToken,
} from "./volumePurchase.js";
import type { VppApiConfig } from "./volumePurchase.js";
import { VppError } from "./errors.js";
import type {
  VppAssetPatch,
  VppAssetRecord,
  VppAssignmentPatch,
  VppAssignmentRecord,
  VppCataloguePatch,
  VppStore,
  VppTenantPatch,
  VppTenantRecord,
} from "./vppStore.js";

/**
 * Tenant-scoped Apple Apps and Books operations.
 *
 * Apple HTTP lives in `volumePurchase.ts`; every row read and write goes
 * through the `VppStore` port. The host supplies the adapter, so this module
 * has no Drizzle, schema or database dependency.
 */

const now = () => new Date();

const fail = (kind: VppError["kind"], message: string, cause?: unknown) =>
  new VppError({ kind, message, cause });

const notConfigured = () =>
  fail("not_configured", "Apple Apps and Books (VPP) is not configured for this tenant.");

const mapVppError = <A, R>(effect: Effect.Effect<A, unknown, R>) =>
  effect.pipe(
    Effect.mapError((cause) =>
      cause instanceof VppError ? cause : fail("upstream", describeAppleError(cause), cause),
    ),
  );

const iso = (value: Date | null | undefined) =>
  value == null ? null : (value instanceof Date ? value : new Date(value)).toISOString();

export type VppTokenRow = VppTenantRecord;

export type VppAssetRow = VppAssetRecord;

export type DeviceVppAssignmentRow = VppAssignmentRecord;

export const loadVppToken = (
  store: VppStore,
  organizationId: string,
): Effect.Effect<VppTenantRecord | undefined, unknown> => store.loadTenant(organizationId);

export type VppInfo = {
  readonly configured: boolean;
  readonly status: VppTenantRecord["status"];
  readonly appleOrgId: string | null;
  readonly tokenExpiresAt: string | null;
  readonly lastSyncedAt: string | null;
  readonly lastError: string | null;
  readonly assets: number;
  readonly totalLicenses: number;
  readonly availableLicenses: number;
  readonly assignedLicenses: number;
  readonly createdAt: string | null;
  readonly updatedAt: string | null;
};

export const vppInfo = (
  store: VppStore,
  organizationId: string,
): Effect.Effect<VppInfo, VppError> =>
  Effect.gen(function* () {
    const row = yield* store.loadTenant(organizationId);
    const assets = yield* store.listAssets(organizationId);

    return {
      configured: Boolean(row),
      status: row?.status ?? "unconfigured",
      appleOrgId: row?.appleOrgId ?? null,
      tokenExpiresAt: iso(row?.tokenExpiry ?? null),
      lastSyncedAt: iso(row?.lastSyncedAt ?? null),
      lastError: row?.lastError ?? null,
      assets: assets.length,
      totalLicenses: assets.reduce((sum, asset) => sum + asset.totalLicenses, 0),
      availableLicenses: assets.reduce((sum, asset) => sum + asset.availableLicenses, 0),
      assignedLicenses: assets.reduce((sum, asset) => sum + asset.assignedLicenses, 0),
      createdAt: iso(row?.createdAt ?? null),
      updatedAt: iso(row?.updatedAt ?? null),
    };
  }).pipe(mapVppError);

const writeTenant = (
  store: VppStore,
  organizationId: string,
  patch: VppTenantPatch,
  existing: VppTenantRecord | undefined,
) =>
  existing ? store.updateTenant(organizationId, patch) : store.insertTenant(organizationId, patch);

export const saveVppToken = (input: {
  readonly store: VppStore;
  readonly organizationId: string;
  readonly authSecret?: string;
  readonly upload: { readonly content: string; readonly encoding?: "text" | "base64" };
  readonly config?: VppApiConfig;
}): Effect.Effect<VppInfo, VppError> =>
  Effect.gen(function* () {
    if (!input.authSecret)
      return yield* Effect.fail(
        fail("not_configured", "AUTH_SECRET is required to store the Apps and Books token."),
      );

    const token = yield* parseVppTokenUpload(input.upload);

    const sealed = yield* Effect.tryPromise({
      try: () => sealVppToken(input.authSecret!, token),
      catch: (cause) => fail("upstream", "Could not seal the Apps and Books token.", cause),
    });

    const existing = yield* input.store.loadTenant(input.organizationId);
    yield* writeTenant(
      input.store,
      input.organizationId,
      {
        encryptedToken: sealed,
        tokenExpiry: token.expiresAt,
        appleOrgId: token.orgName,
        status: "active",
        lastError: null,
        updatedAt: now(),
      },
      existing,
    );

    // Validate against Apple immediately so an expired/revoked token is
    // reported instead of silently accepted.
    const client = makeVppClient(input.config);

    const validation = yield* client.listAssets(token.contentToken).pipe(Effect.result);

    if (Predicate.isTagged(validation, "Failure")) {
      yield* writeTenant(
        input.store,
        input.organizationId,
        {
          status: "error",
          lastError: describeAppleError(validation.failure.message),
          updatedAt: now(),
        },
        existing ?? (yield* input.store.loadTenant(input.organizationId)),
      );

      return yield* Effect.fail(validation.failure);
    }

    return yield* vppInfo(input.store, input.organizationId);
  }).pipe(mapVppError);

export const clearVppToken = (input: {
  readonly store: VppStore;
  readonly organizationId: string;
}): Effect.Effect<void, VppError> =>
  Effect.gen(function* () {
    yield* input.store.deleteTenant(input.organizationId);
  }).pipe(mapVppError);

export const syncVppAssets = (input: {
  readonly store: VppStore;
  readonly organizationId: string;
  readonly authSecret?: string;
  readonly config?: VppApiConfig;
  /** Optional ABM app metadata keyed by adamId (name/bundle id enrichment). */
  readonly appMetadata?: ReadonlyMap<string, { name?: string; bundleId?: string }>;
}): Effect.Effect<
  {
    readonly assets: number;
    readonly totalLicenses: number;
    readonly availableLicenses: number;
    readonly assignedLicenses: number;
    readonly lastSyncedAt: string;
  },
  VppError
> =>
  Effect.gen(function* () {
    const row = yield* input.store.loadTenant(input.organizationId);

    if (!row) return yield* Effect.fail(notConfigured());

    if (!input.authSecret)
      return yield* Effect.fail(
        fail("not_configured", "AUTH_SECRET is required to decrypt the Apps and Books token."),
      );

    const token = yield* openVppToken(input.authSecret!, row.encryptedToken);

    if (token.expiresAt.getTime() <= Date.now())
      return yield* Effect.fail(
        fail("expired", "The Apps and Books token has expired. Download a new token."),
      );

    const client = makeVppClient(input.config);

    const remote = yield* client.listAssets(token.contentToken);

    const catalogue = yield* input.store.listCatalogue(input.organizationId);

    const catalogueByStoreId = new Map(
      catalogue.flatMap((app) => (app.storeId ? [[app.storeId, app] as const] : [])),
    );

    const local = yield* input.store.listAssets(input.organizationId);

    const localByAdamId = new Map(local.map((asset) => [asset.adamId, asset]));
    const remoteIds = new Set(remote.map((asset) => asset.adamId));

    const catalogueByBundleId = new Map(
      catalogue.flatMap((app) => (app.bundleId ? [[app.bundleId, app] as const] : [])),
    );

    for (const asset of remote) {
      const existing = localByAdamId.get(asset.adamId);
      const metadata = input.appMetadata?.get(asset.adamId);

      const catalogueEntry =
        catalogueByStoreId.get(asset.adamId) ??
        (asset.bundleId ? catalogueByBundleId.get(asset.bundleId) : undefined);

      const name = metadata?.name ?? asset.name ?? catalogueEntry?.name ?? `App ${asset.adamId}`;
      const bundleId = metadata?.bundleId ?? asset.bundleId ?? catalogueEntry?.bundleId ?? null;

      // A purchased app is only useful if it can be assigned and installed, so
      // the sync maintains the catalogue entry alongside the licence counts.
      // App Store ID is the stable identity Apple reports; an entry that already
      // has a different source (for example an uploaded build) is not rewritten.
      if (!catalogueEntry) {
        yield* input.store.insertCatalogue(input.organizationId, {
          name,
          bundleId,
          storeId: asset.adamId,
          platform: "apple",
          source: "store",
          version: null,
          manifestUrl: null,
          fileName: null,
          contentType: null,
          size: null,
          sha256: null,
          r2Key: null,
          notes: "Synced from Apple Apps and Books",
        });
      } else {
        const patch: VppCataloguePatch = {};

        if (catalogueEntry.name !== name) patch.name = name;

        if (bundleId && catalogueEntry.bundleId !== bundleId) patch.bundleId = bundleId;

        if (Object.keys(patch).length > 0)
          yield* input.store.updateCatalogue(input.organizationId, catalogueEntry.id, patch);
      }

      const patch: VppAssetPatch = {
        name,
        bundleId,
        totalLicenses: asset.totalCount,
        availableLicenses: asset.availableCount,
        assignedLicenses: asset.assignedCount,
        retiredLicenses: asset.retiredCount,
        pricingParam: asset.pricingParam ?? null,
        deviceAssignable: asset.deviceAssignable,
        revocable: asset.revocable,
        productType: asset.productType ?? null,
        supportedPlatforms: asset.supportedPlatforms,
        lastSyncedAt: now(),
        updatedAt: now(),
      };

      if (existing) {
        yield* input.store.updateAsset(input.organizationId, asset.adamId, patch);
      } else {
        yield* input.store.insertAsset(input.organizationId, {
          adamId: asset.adamId,
          createdAt: now(),
          ...patch,
        });
      }
    }

    // Assets no longer reported keep their row (assignment history) but
    // report zero availability so the UI cannot offer a stale licence.
    for (const asset of local) {
      if (remoteIds.has(asset.adamId)) continue;
      yield* input.store.updateAsset(input.organizationId, asset.adamId, {
        totalLicenses: 0,
        availableLicenses: 0,
        assignedLicenses: 0,
        retiredLicenses: 0,
        lastSyncedAt: now(),
        updatedAt: now(),
      });
    }

    const result = {
      assets: remote.length,
      totalLicenses: remote.reduce((sum, asset) => sum + asset.totalCount, 0),
      availableLicenses: remote.reduce((sum, asset) => sum + asset.availableCount, 0),
      assignedLicenses: remote.reduce((sum, asset) => sum + asset.assignedCount, 0),
    };

    const syncedAt = now();
    yield* input.store.updateTenant(input.organizationId, {
      status: "active",
      lastSyncedAt: syncedAt,
      lastError: null,
      updatedAt: syncedAt,
    });

    return { ...result, lastSyncedAt: syncedAt.toISOString() };
  }).pipe(
    Effect.catch((error) =>
      Effect.gen(function* () {
        yield* Effect.gen(function* () {
          yield* input.store.updateTenant(input.organizationId, {
            status: "error",
            lastError: describeAppleError(error instanceof VppError ? error.message : error),
            updatedAt: now(),
          });
        }).pipe(Effect.catch(() => Effect.void));

        return yield* Effect.fail(error);
      }),
    ),
    mapVppError,
  );

export const findVppAsset = (
  store: VppStore,
  organizationId: string,
  adamId: string,
): Effect.Effect<VppAssetRecord | undefined, unknown> => store.findAsset(organizationId, adamId);

export const findVppAssetByStoreId = (
  store: VppStore,
  organizationId: string,
  storeId: string,
): Effect.Effect<VppAssetRecord | undefined, unknown> =>
  findVppAsset(store, organizationId, storeId);

const updateAssetCounts = (
  store: VppStore,
  organizationId: string,
  adamId: string,
  direction: "consume" | "release",
): Effect.Effect<void, unknown> =>
  Effect.gen(function* () {
    const asset = yield* findVppAsset(store, organizationId, adamId);

    if (!asset) return;

    const available =
      direction === "consume"
        ? Math.max(0, asset.availableLicenses - 1)
        : asset.availableLicenses + 1;

    const assigned =
      direction === "consume"
        ? asset.assignedLicenses + 1
        : Math.max(0, asset.assignedLicenses - 1);

    yield* store.updateAsset(organizationId, adamId, {
      availableLicenses: available,
      assignedLicenses: assigned,
      updatedAt: now(),
    });
  });

export type VppAssignResult = {
  readonly deviceId: string;
  readonly serial: string;
  readonly adamId: string;
  readonly eventId?: string;
};

/**
 * Consume one licence and associate it with a device serial. Idempotent: an
 * existing `assigned` row is returned without contacting Apple again.
 */
export const assignVppLicence = (input: {
  readonly store: VppStore;
  readonly organizationId: string;
  readonly deviceId: string;
  readonly adamId: string;
  readonly authSecret?: string;
  readonly config?: VppApiConfig;
}): Effect.Effect<VppAssignResult, VppError> =>
  Effect.gen(function* () {
    const row = yield* input.store.loadTenant(input.organizationId);

    if (!row) return yield* Effect.fail(notConfigured());

    if (!input.authSecret)
      return yield* Effect.fail(
        fail("not_configured", "AUTH_SECRET is required to decrypt the Apps and Books token."),
      );

    const device = yield* input.store.findDevice(input.organizationId, input.deviceId);

    if (!device) return yield* Effect.fail(fail("not_found", "Device not found in this tenant."));

    if (!device.serial)
      return yield* Effect.fail(
        fail("conflict", "The device has no serial number; VPP licences are assigned by serial."),
      );

    // A VPP install is addressed by the application's store id (adamId), which
    // the caller passes through `findVppAssetByStoreId`.
    const assetId = input.adamId;

    if (!assetId) return yield* Effect.fail(fail("invalid_token", "No VPP asset was selected."));

    const asset = yield* findVppAsset(input.store, input.organizationId, assetId);

    if (!asset)
      return yield* Effect.fail(fail("not_found", "No VPP licence pool exists for this app."));

    if (!asset.deviceAssignable)
      return yield* Effect.fail(
        fail(
          "conflict",
          "This VPP asset cannot be assigned to devices (it is user-assignable only).",
        ),
      );

    if (asset.availableLicenses <= 0)
      return yield* Effect.fail(fail("no_license", "No VPP licences are available for this app."));

    const existing = yield* input.store.findAssignment(input.organizationId, device.id, assetId);

    if (existing?.state === "assigned")
      return {
        deviceId: device.id,
        serial: device.serial,
        adamId: assetId,
        eventId: existing.eventId ?? undefined,
      };

    const token = yield* openVppToken(input.authSecret!, row.encryptedToken);

    if (token.expiresAt.getTime() <= Date.now())
      return yield* Effect.fail(fail("expired", "The Apps and Books token has expired."));

    const client = makeVppClient(input.config);

    const associated = yield* client.associateAssets(token.contentToken, {
      adamId: assetId,
      pricingParam: asset.pricingParam ?? undefined,
      serialNumbers: [device.serial!],
    });

    const timestamp = now();

    const patch: VppAssignmentPatch = {
      serial: device.serial,
      pricingParam: asset.pricingParam,
      state: "assigned",
      eventId: associated.eventId ?? null,
      lastError: null,
      updatedAt: timestamp,
    };

    if (existing) {
      yield* input.store.updateAssignment(input.organizationId, device.id, assetId, patch);
    } else {
      yield* input.store.insertAssignment(input.organizationId, {
        deviceId: device.id,
        adamId: assetId,
        createdAt: timestamp,
        ...patch,
      });
    }

    yield* updateAssetCounts(input.store, input.organizationId, assetId, "consume");

    return {
      deviceId: device.id,
      serial: device.serial,
      adamId: assetId,
      eventId: associated.eventId,
    };
  }).pipe(
    Effect.catch((error) =>
      Effect.gen(function* () {
        // Record a failed attempt so the device UI can explain why no licence
        // was consumed. Do not decrement counts on failure.
        const device = yield* input.store.findDevice(input.organizationId, input.deviceId);

        const assetId = input.adamId;

        if (device && assetId) {
          const existing = yield* input.store.findAssignment(
            input.organizationId,
            device.id,
            assetId,
          );

          const patch: VppAssignmentPatch = {
            serial: device.serial ?? "",
            state: "failed",
            lastError: describeAppleError(error instanceof VppError ? error.message : error),
            updatedAt: now(),
          };

          if (existing) {
            yield* input.store.updateAssignment(input.organizationId, device.id, assetId, patch);
          } else {
            yield* input.store.insertAssignment(input.organizationId, {
              deviceId: device.id,
              adamId: assetId,
              pricingParam: null,
              eventId: null,
              createdAt: now(),
              ...patch,
            });
          }
        }

        return yield* Effect.fail(error);
      }),
    ),
    mapVppError,
  );

export const releaseVppLicence = (input: {
  readonly store: VppStore;
  readonly organizationId: string;
  readonly deviceId: string;
  readonly adamId: string;
  readonly authSecret?: string;
  readonly config?: VppApiConfig;
}): Effect.Effect<{ readonly released: boolean; readonly eventId?: string }, VppError> =>
  Effect.gen(function* () {
    const row = yield* input.store.loadTenant(input.organizationId);

    if (!row) return yield* Effect.fail(notConfigured());

    if (!input.authSecret)
      return yield* Effect.fail(
        fail("not_configured", "AUTH_SECRET is required to decrypt the Apps and Books token."),
      );

    const device = yield* input.store.findDevice(input.organizationId, input.deviceId);

    if (!device?.serial)
      return yield* Effect.fail(fail("not_found", "Device not found in this tenant."));

    const asset = yield* findVppAsset(input.store, input.organizationId, input.adamId);

    if (!asset)
      return yield* Effect.fail(fail("not_found", "No VPP licence pool exists for this app."));

    if (!asset.revocable)
      return yield* Effect.fail(
        fail("conflict", "This VPP licence is irrevocable and cannot be returned to the pool."),
      );

    const assignment = yield* input.store.findAssignment(
      input.organizationId,
      device.id,
      input.adamId,
    );

    if (assignment?.state !== "assigned")
      return yield* Effect.fail(
        fail("conflict", "This device has no active VPP licence assignment for the app."),
      );

    const token = yield* openVppToken(input.authSecret!, row.encryptedToken);

    const client = makeVppClient(input.config);

    const result = yield* client.disassociateAssets(token.contentToken, {
      adamId: input.adamId,
      pricingParam: asset.pricingParam ?? undefined,
      serialNumbers: [device.serial!],
    });

    yield* input.store.updateAssignment(input.organizationId, device.id, input.adamId, {
      state: "revoked",
      lastError: null,
      eventId: result.eventId ?? null,
      updatedAt: now(),
    });
    yield* updateAssetCounts(input.store, input.organizationId, input.adamId, "release");

    return { released: true, eventId: result.eventId };
  }).pipe(mapVppError);

/** How often a configured Apps and Books token is refreshed automatically. */
export const VPP_SCHEDULED_SYNC_INTERVAL_MS = 24 * 60 * 60 * 1000;

export type ScheduledVppSyncResult = {
  readonly tenants: number;
  readonly synced: number;
  readonly failed: number;
};

/**
 * Refresh every tenant's Apps and Books assets whose last sync is older than a
 * day.
 *
 * The manual sync endpoint stays the way to force a refresh; this is the
 * backstop that keeps licence counts, assignment names and catalogue rows
 * current when nobody opens the page. Failures are recorded on the token row by
 * `syncVppAssets` and never abort other tenants.
 */
export const syncScheduledVppAssets = (input: {
  readonly store: VppStore;
  readonly authSecret?: string;
  readonly config?: VppApiConfig;
  readonly now?: Date;
  readonly intervalMs?: number;
}): Effect.Effect<ScheduledVppSyncResult, unknown, never> =>
  Effect.gen(function* () {
    if (!input.authSecret) return { tenants: 0, synced: 0, failed: 0 };

    const now = input.now ?? new Date();
    const interval = input.intervalMs ?? VPP_SCHEDULED_SYNC_INTERVAL_MS;
    const cutoff = now.getTime() - interval;

    const tokens = yield* input.store.listTenants();

    const due = tokens.filter((token) => {
      if (token.status === "unconfigured") return false;

      if (!token.lastSyncedAt) return true;

      const lastSyncedAt =
        token.lastSyncedAt instanceof Date ? token.lastSyncedAt : new Date(token.lastSyncedAt);

      return Number.isNaN(lastSyncedAt.getTime()) || lastSyncedAt.getTime() <= cutoff;
    });

    const outcomes = yield* Effect.forEach(
      due,
      (token) =>
        syncVppAssets({
          store: input.store,
          organizationId: token.organizationId,
          authSecret: input.authSecret,
          config: input.config,
        }).pipe(Effect.result),
      { concurrency: 4 },
    );

    return {
      tenants: due.length,
      synced: outcomes.filter((outcome) => Predicate.isTagged(outcome, "Success")).length,
      failed: outcomes.filter((outcome) => Predicate.isTagged(outcome, "Failure")).length,
    };
  });
