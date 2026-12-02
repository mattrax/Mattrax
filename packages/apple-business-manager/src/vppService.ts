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
  VppAssetInsert,
  VppAssetPatch,
  VppAssetRecord,
  VppAssignmentInsert,
  VppAssignmentPatch,
  VppAssignmentRecord,
  VppCatalogueInsert,
  VppCataloguePatch,
  VppDeviceRecord,
  VppStore,
  VppTenantPatch,
  VppTenantRecord,
  VppUserAssignmentInsert,
  VppUserAssignmentPatch,
  VppUserAssignmentRecord,
  VppUserRecord,
} from "./vppStore.js";

/**
 * Tenant-scoped Apple Apps and Books operations.
 *
 * Apple HTTP lives in `volumePurchase.ts`; every row read and write goes
 * through the `VppStore` port. The host supplies the adapter, so this module
 * has no Drizzle, schema or database dependency.
 */

const now = () => new Date();

/**
 * Rows per mirrored write. A chunk is one multi-row statement plus its
 * checkpoint, which keeps a large catalogue's round trips bounded without
 * holding a transaction open for the whole listing.
 */
const SYNC_CHUNK_SIZE = 200;

/**
 * Identify the inventory a checkpoint belongs to. The digest covers every
 * remote Apple id, so a listing that changed between attempts cannot resume
 * into the wrong chunk.
 */
const inventoryFingerprint = (adamIds: ReadonlyArray<string>) =>
  Effect.promise(async () => {
    const digest = await crypto.subtle.digest(
      "SHA-256",
      new TextEncoder().encode(adamIds.join("\n")),
    );

    return Array.from(new Uint8Array(digest), (byte) => byte.toString(16).padStart(2, "0")).join(
      "",
    );
  });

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
    // A pending user association has already reserved locally but Apple's
    // inventory predates the event. Subtract those reservations while writing
    // the remote counts, otherwise every sync hands the same seat out twice.
    const pendingSeats = new Map<string, number>();

    for (const assignment of yield* input.store.listPendingUserAssignments(input.organizationId))
      pendingSeats.set(assignment.adamId, (pendingSeats.get(assignment.adamId) ?? 0) + 1);

    const localByAdamId = new Map(local.map((asset) => [asset.adamId, asset]));
    const remoteIds = new Set(remote.map((asset) => asset.adamId));

    const catalogueByBundleId = new Map(
      catalogue.flatMap((app) => (app.bundleId ? [[app.bundleId, app] as const] : [])),
    );

    // Deterministic order, so a checkpoint always describes the same prefix of
    // the listing even when Apple returns the pages in another order.
    const sorted = [...remote].sort((left, right) => left.adamId.localeCompare(right.adamId));

    const catalogueUpdates: Array<{ id: string; patch: VppCataloguePatch }> = [];
    /**
     * Each remote asset with the catalogue entry it creates, if any. The pair
     * keeps a chunk's assets and its new catalogue rows in one transaction.
     */
    const pairs: Array<{ asset: VppAssetInsert; catalogue?: VppCatalogueInsert }> = [];

    for (const asset of sorted) {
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
      let catalogueInsert: VppCatalogueInsert | undefined;

      if (!catalogueEntry) {
        catalogueInsert = {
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
        };
      } else {
        const patch: VppCataloguePatch = {};

        if (catalogueEntry.name !== name) patch.name = name;

        if (bundleId && catalogueEntry.bundleId !== bundleId) patch.bundleId = bundleId;

        if (Object.keys(patch).length > 0) catalogueUpdates.push({ id: catalogueEntry.id, patch });
      }

      const patch: VppAssetPatch = {
        name,
        bundleId,
        totalLicenses: asset.totalCount,
        availableLicenses: Math.max(
          0,
          asset.availableCount - (pendingSeats.get(asset.adamId) ?? 0),
        ),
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

      pairs.push({
        asset: {
          adamId: asset.adamId,
          // Keep the original creation time when the row already exists.
          createdAt: existing?.createdAt ?? now(),
          ...patch,
        },
        ...(catalogueInsert ? { catalogue: catalogueInsert } : {}),
      });
    }

    const fingerprint = yield* inventoryFingerprint(sorted.map((asset) => asset.adamId));

    const chunks = chunk(pairs, SYNC_CHUNK_SIZE);

    const checkpoint = row.syncCheckpoint;
    const resumeFrom =
      checkpoint && checkpoint.fingerprint === fingerprint
        ? Math.min(checkpoint.completed, chunks.length)
        : 0;

    for (let index = resumeFrom; index < chunks.length; index++) {
      const batch = chunks[index]!;

      yield* input.store.writeAssetChunk(
        input.organizationId,
        {
          assets: batch.map((pair) => pair.asset),
          catalogue: batch.flatMap((pair) => (pair.catalogue ? [pair.catalogue] : [])),
        },
        { fingerprint, completed: index + 1 },
      );
    }

    // Catalogue metadata moves rarely (a renamed App Store app), so the few
    // patches are applied after the bulk write rather than widened into it.
    for (const update of catalogueUpdates)
      yield* input.store.updateCatalogue(input.organizationId, update.id, update.patch);

    // Assets no longer reported keep their row (assignment history) but
    // report zero availability so the UI cannot offer a stale licence. The set
    // difference is computed in memory and applied with one statement.
    const stale = local.filter((asset) => !remoteIds.has(asset.adamId));

    if (stale.length > 0)
      yield* input.store.markAssetsUnavailable(
        input.organizationId,
        stale.map((asset) => asset.adamId),
      );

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
      // The run completed, so no future run should resume from it.
      syncCheckpoint: null,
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

export type VppAssignBatchResult = {
  readonly assigned: ReadonlyArray<VppAssignResult>;
  readonly failed: ReadonlyArray<{
    readonly deviceId: string;
    readonly serial: string | null;
    readonly message: string;
  }>;
};

type MutableVppAssignBatchResult = {
  assigned: Array<VppAssignResult>;
  failed: Array<{ deviceId: string; serial: string | null; message: string }>;
};

/** Serial numbers per Apple associate request. */
const VPP_ASSOCIATE_BATCH_SIZE = 100;

const chunk = <T>(values: ReadonlyArray<T>, size: number): T[][] => {
  const chunks: T[][] = [];

  for (let index = 0; index < values.length; index += size)
    chunks.push(values.slice(index, index + size));

  return chunks;
};

/**
 * Consume one licence per device for a fan-out. Tenant, token, asset, devices
 * and assignments are loaded once, serials are associated in bounded Apple
 * calls, and the pool counts move once. Per-device failures are returned so
 * the caller can report them without failing the whole install.
 */
export const assignVppLicences = (input: {
  readonly store: VppStore;
  readonly organizationId: string;
  readonly deviceIds: ReadonlyArray<string>;
  readonly adamId: string;
  readonly authSecret?: string;
  readonly config?: VppApiConfig;
}): Effect.Effect<VppAssignBatchResult, VppError> =>
  Effect.gen(function* () {
    const requested = [...new Set(input.deviceIds)];
    const result: MutableVppAssignBatchResult = { assigned: [], failed: [] };

    if (requested.length === 0) return result;

    const row = yield* input.store.loadTenant(input.organizationId);

    if (!row) return yield* Effect.fail(notConfigured());

    if (!input.authSecret)
      return yield* Effect.fail(
        fail("not_configured", "AUTH_SECRET is required to decrypt the Apps and Books token."),
      );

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

    const token = yield* openVppToken(input.authSecret, row.encryptedToken);

    if (token.expiresAt.getTime() <= Date.now())
      return yield* Effect.fail(fail("expired", "The Apps and Books token has expired."));

    const devices = yield* input.store.findDevices(input.organizationId, requested);
    const deviceById = new Map(devices.map((device) => [device.id, device]));
    const assignments = yield* input.store.listAssignments(input.organizationId, assetId);
    const assignmentByDevice = new Map(
      assignments.map((assignment) => [assignment.deviceId, assignment]),
    );
    const timestamp = now();
    const failedMessages = new Map<string, string>();
    const assignedDevices: Array<{ device: VppDeviceRecord; eventId?: string }> = [];
    const pending: Array<{ device: VppDeviceRecord; serial: string }> = [];
    let available = asset.availableLicenses;

    for (const deviceId of requested) {
      const device = deviceById.get(deviceId);

      if (!device) {
        result.failed.push({ deviceId, serial: null, message: "Device not found in this tenant." });
        continue;
      }

      if (!device.serial) {
        failedMessages.set(
          device.id,
          "The device has no serial number; VPP licences are assigned by serial.",
        );
        result.failed.push({
          deviceId: device.id,
          serial: null,
          message: "The device has no serial number; VPP licences are assigned by serial.",
        });
        continue;
      }

      const existing = assignmentByDevice.get(device.id);

      if (existing?.state === "assigned") {
        assignedDevices.push({ device, eventId: existing.eventId ?? undefined });
        result.assigned.push({
          deviceId: device.id,
          serial: device.serial,
          adamId: assetId,
          eventId: existing.eventId ?? undefined,
        });
        continue;
      }

      if (available <= 0) {
        const message = "No VPP licences are available for this app.";

        failedMessages.set(device.id, message);
        result.failed.push({ deviceId: device.id, serial: device.serial, message });
        continue;
      }

      available -= 1;
      pending.push({ device, serial: device.serial });
    }

    if (pending.length > 0) {
      const client = makeVppClient(input.config);

      for (const batch of chunk(pending, VPP_ASSOCIATE_BATCH_SIZE)) {
        const associated = yield* client
          .associateAssets(token.contentToken, {
            adamId: assetId,
            pricingParam: asset.pricingParam ?? undefined,
            serialNumbers: batch.map((entry) => entry.serial),
          })
          .pipe(Effect.result);

        if (Predicate.isTagged(associated, "Failure")) {
          const message = describeAppleError(associated.failure.message);

          for (const entry of batch) {
            failedMessages.set(entry.device.id, message);
            result.failed.push({ deviceId: entry.device.id, serial: entry.serial, message });
          }

          continue;
        }

        for (const entry of batch) {
          assignedDevices.push({ device: entry.device, eventId: associated.success.eventId });
          result.assigned.push({
            deviceId: entry.device.id,
            serial: entry.serial,
            adamId: assetId,
            eventId: associated.success.eventId,
          });
        }
      }
    }

    const inserts: Array<VppAssignmentInsert> = [];
    const updates: Array<{ deviceId: string; patch: VppAssignmentPatch }> = [];

    for (const entry of assignedDevices) {
      const patch: VppAssignmentPatch = {
        serial: entry.device.serial!,
        pricingParam: asset.pricingParam,
        state: "assigned",
        eventId: entry.eventId ?? null,
        lastError: null,
        updatedAt: timestamp,
      };

      if (assignmentByDevice.has(entry.device.id))
        updates.push({ deviceId: entry.device.id, patch });
      else
        inserts.push({
          deviceId: entry.device.id,
          adamId: assetId,
          createdAt: timestamp,
          ...patch,
        });
    }

    for (const [deviceId, message] of failedMessages) {
      const device = deviceById.get(deviceId);
      const patch: VppAssignmentPatch = {
        serial: device?.serial ?? "",
        state: "failed",
        lastError: message,
        updatedAt: timestamp,
      };

      if (assignmentByDevice.has(deviceId)) updates.push({ deviceId, patch });
      else inserts.push({ deviceId, adamId: assetId, createdAt: timestamp, ...patch });
    }

    yield* input.store.insertAssignments(input.organizationId, inserts);

    for (const update of updates)
      yield* input.store.updateAssignment(
        input.organizationId,
        update.deviceId,
        assetId,
        update.patch,
      );

    const consumed = result.assigned.filter(
      (entry) => assignmentByDevice.get(entry.deviceId)?.state !== "assigned",
    ).length;

    if (consumed > 0)
      yield* input.store.updateAsset(input.organizationId, assetId, {
        availableLicenses: Math.max(0, asset.availableLicenses - consumed),
        assignedLicenses: asset.assignedLicenses + consumed,
        updatedAt: timestamp,
      });

    return result;
  }).pipe(mapVppError);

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

export type VppUserAssignResult = {
  readonly userId: string;
  readonly clientUserId: string;
  readonly adamId: string;
  readonly eventId?: string;
};

export type VppUserAssignBatchResult = {
  readonly assigned: ReadonlyArray<VppUserAssignResult>;
  /** Seats reserved and accepted by Apple, waiting for its asynchronous event. */
  readonly pending: ReadonlyArray<VppUserAssignResult>;
  readonly failed: ReadonlyArray<{
    readonly userId: string;
    readonly clientUserId: string | null;
    readonly message: string;
  }>;
};

type MutableVppUserAssignBatchResult = {
  assigned: Array<VppUserAssignResult>;
  pending: Array<VppUserAssignResult>;
  failed: Array<{ userId: string; clientUserId: string | null; message: string }>;
};

/** Apple Account identifiers per user associate request. */
const VPP_USER_ASSOCIATE_BATCH_SIZE = 100;

/**
 * Apple matches these identifiers case-insensitively. Normalise before the
 * unique lookup and the Apple call so the local row and Apple cannot disagree
 * about casing after a successful association.
 */
export const normaliseAppleAccount = (value: string | null | undefined): string =>
  value?.trim().toLowerCase() ?? "";

const userConflictMessage = (clientUserId: string) =>
  `The Apple Account ${clientUserId} already holds a licence for this app. Release it before assigning the seat to another directory person.`;

/** Union the newly granting groups with the ones already recorded. */
const mergedScopeGroupIds = (
  existing: ReadonlyArray<string> | null | undefined,
  requested: ReadonlyArray<string> | undefined,
): ReadonlyArray<string> | null => {
  const groups = [...new Set([...(existing ?? []), ...(requested ?? [])])];

  return groups.length > 0 ? groups : null;
};

/**
 * The scope a seat should keep after an assign request. A direct person clears
 * group scope; a group request adds to the stored set, so assigning group B
 * after A still releases only once the person leaves both.
 */
const nextScopeGroupIds = (
  input: {
    readonly scopeGroupIdsByUser?: ReadonlyMap<string, ReadonlyArray<string>>;
    readonly directUserIds?: ReadonlySet<string>;
  },
  userId: string,
  existing: ReadonlyArray<string> | null | undefined,
): ReadonlyArray<string> | null =>
  input.directUserIds?.has(userId)
    ? null
    : mergedScopeGroupIds(existing, input.scopeGroupIdsByUser?.get(userId));

/**
 * Consume one licence per directory person and associate it with that
 * person's Apple Account.
 *
 * Apple's user assignment is keyed by `clientUserId`, normally the Managed
 * Apple Account address. Mattrax uses the directory email, stores it with the
 * assignment so a later rename cannot orphan the seat, and refuses to assign
 * one Apple Account twice for the same asset.
 */
export const assignVppUserLicences = (input: {
  readonly store: VppStore;
  readonly organizationId: string;
  readonly userIds: ReadonlyArray<string>;
  readonly adamId: string;
  /**
   * Directory user-group ids that grant each person's seat. Omitted for a
   * direct assignment. Recorded so the scheduled sweep can reclaim a seat when
   * the person leaves every granting group.
   */
  readonly scopeGroupIdsByUser?: ReadonlyMap<string, ReadonlyArray<string>>;
  /** People explicitly named in the request; their seat has no group scope. */
  readonly directUserIds?: ReadonlySet<string>;
  readonly authSecret?: string;
  readonly config?: VppApiConfig;
}): Effect.Effect<VppUserAssignBatchResult, VppError> => {
  /** Reservations still owned by this call; an unexpected defect releases them. */
  const reservedUserIds = new Set<string>();
  const persistedUserIds = new Set<string>();

  return Effect.gen(function* () {
    const requested = [...new Set(input.userIds)];
    const result: MutableVppUserAssignBatchResult = { assigned: [], pending: [], failed: [] };

    if (requested.length === 0) return result;

    const row = yield* input.store.loadTenant(input.organizationId);

    if (!row) return yield* Effect.fail(notConfigured());

    if (!input.authSecret)
      return yield* Effect.fail(
        fail("not_configured", "AUTH_SECRET is required to decrypt the Apps and Books token."),
      );

    const assetId = input.adamId;

    if (!assetId) return yield* Effect.fail(fail("invalid_token", "No VPP asset was selected."));

    const asset = yield* findVppAsset(input.store, input.organizationId, assetId);

    if (!asset)
      return yield* Effect.fail(fail("not_found", "No VPP licence pool exists for this app."));

    const users = yield* input.store.findUsers(input.organizationId, requested);
    const userById = new Map(users.map((user) => [user.id, user]));
    const assignments = yield* input.store.listUserAssignments(input.organizationId, assetId);
    const assignmentByUser = new Map(
      assignments.map((assignment) => [assignment.userId, assignment]),
    );
    const assignmentByAccount = new Map(
      assignments
        .filter(
          (assignment) =>
            (assignment.state === "assigned" || assignment.state === "pending") &&
            assignment.clientUserId !== null,
        )
        .map((assignment) => [assignment.clientUserId, assignment]),
    );

    const timestamp = now();
    const failedMessages = new Map<string, string>();
    const assignedUsers: Array<{
      user: VppUserRecord;
      clientUserId: string;
      eventId?: string;
      /** False for an idempotent retry that never reserved a new seat. */
      reserved: boolean;
    }> = [];
    const pendingUsers: Array<{
      user: VppUserRecord;
      clientUserId: string;
      eventId: string;
      message: string;
    }> = [];
    const pending: Array<{ user: VppUserRecord; clientUserId: string }> = [];
    const seenAccounts = new Set<string>();

    for (const userId of requested) {
      const user = userById.get(userId);

      if (!user) {
        result.failed.push({
          userId,
          clientUserId: null,
          message: "Directory person not found in this tenant.",
        });
        continue;
      }

      // An explicit Apple Account wins over the directory address: a Managed
      // Apple Account or personal Apple Account registered for volume
      // purchasing is often not the person's mail address.
      const clientUserId = normaliseAppleAccount(user.appleAccount || user.email);

      if (!clientUserId) {
        const message =
          "The directory person has no Apple Account, so Apple cannot associate a user licence. Set an Apple Account on the person or add an email address.";
        failedMessages.set(user.id, message);
        result.failed.push({ userId: user.id, clientUserId: null, message });
        continue;
      }

      if (user.disabled) {
        const message =
          "The directory person is disabled. Enable the account before assigning a user licence.";
        failedMessages.set(user.id, message);
        result.failed.push({ userId: user.id, clientUserId, message });
        continue;
      }

      const existing = assignmentByUser.get(user.id);

      if (existing?.state === "assigned") {
        // Idempotent retry: report the Apple Account that is actually stored.
        // Rewriting it to the current directory email without contacting Apple
        // would make the local row and Apple disagree.
        const storedClientUserId = existing.clientUserId ?? clientUserId;

        assignedUsers.push({
          user,
          clientUserId: storedClientUserId,
          eventId: existing.eventId ?? undefined,
          reserved: false,
        });
        continue;
      }

      if (existing?.state === "pending") {
        // A pending event already owns the seat. Starting another association
        // would double-consume it; the scheduled sync settles this row. Its
        // scope still grows, or group B could erase group A while pending.
        const scopeGroupIds = nextScopeGroupIds(input, user.id, existing.scopeGroupIds);

        if (
          JSON.stringify(scopeGroupIds) !== JSON.stringify(existing.scopeGroupIds ?? null)
        )
          yield* input.store.updateUserAssignment(
            input.organizationId,
            user.id,
            assetId,
            { scopeGroupIds, updatedAt: timestamp },
          );

        result.pending.push({
          userId: user.id,
          clientUserId: existing.clientUserId ?? clientUserId,
          adamId: assetId,
          eventId: existing.eventId ?? undefined,
        });
        continue;
      }

      // The unique index protects the write, but Apple would also accept the
      // duplicate request and consume a second seat. Fail before calling out.
      if (seenAccounts.has(clientUserId)) {
        // A failed row here would collide with the winning person's unique
        // Apple Account, so this conflict is reported without history.
        result.failed.push({
          userId: user.id,
          clientUserId,
          message: userConflictMessage(clientUserId),
        });
        continue;
      }

      const owner = assignmentByAccount.get(clientUserId);

      if (owner && owner.userId !== user.id) {
        result.failed.push({
          userId: user.id,
          clientUserId,
          message: userConflictMessage(clientUserId),
        });
        continue;
      }

      seenAccounts.add(clientUserId);
      pending.push({ user, clientUserId });
    }

    /** Persist one row without letting a collision abort the rest of the batch. */
    const persistUser = (
      entry: {
        readonly userId: string;
        readonly eventId?: string | null;
        readonly lastError?: string | null;
      } & (
        | {
            readonly state: "assigned" | "pending" | "revoked";
            readonly clientUserId: string;
          }
        | { readonly state: "failed"; readonly clientUserId: string | null }
      ),
    ): Effect.Effect<boolean, never, never> =>
      Effect.gen(function* () {
        // A failed attempt keeps whatever scope the active row already had.
        // Every active write unions this request's groups with the stored set,
        // so assigning group B after A still leaves both.
        const existingScope = assignmentByUser.get(entry.userId)?.scopeGroupIds;
        const scopeGroupIds =
          entry.state === "failed"
            ? (existingScope ?? null)
            : nextScopeGroupIds(input, entry.userId, existingScope);

        const patch: VppUserAssignmentPatch = {
          clientUserId: entry.clientUserId,
          pricingParam: asset.pricingParam,
          scopeGroupIds,
          state: entry.state,
          eventId: entry.eventId ?? null,
          lastError: entry.lastError ?? null,
          updatedAt: timestamp,
        };

        const insertFields = {
          userId: entry.userId,
          adamId: assetId,
          pricingParam: asset.pricingParam,
          scopeGroupIds,
          eventId: entry.eventId ?? null,
          lastError: entry.lastError ?? null,
          updatedAt: timestamp,
          createdAt: timestamp,
        };
        const insert: VppUserAssignmentInsert =
          entry.state === "failed"
            ? { ...insertFields, state: "failed", clientUserId: entry.clientUserId }
            : { ...insertFields, state: entry.state, clientUserId: entry.clientUserId };

        const outcome = assignmentByUser.has(entry.userId)
          ? yield* input.store
              .updateUserAssignment(input.organizationId, entry.userId, assetId, patch)
              .pipe(Effect.result)
          : yield* input.store
              .insertUserAssignment(input.organizationId, insert)
              .pipe(Effect.result);

        return Predicate.isTagged(outcome, "Success");
      });

    if (pending.length > 0) {
      const token = yield* openVppToken(input.authSecret, row.encryptedToken);

      if (token.expiresAt.getTime() <= Date.now())
        return yield* Effect.fail(fail("expired", "The Apps and Books token has expired."));

      const client = makeVppClient(input.config);
      const reservedPending: typeof pending = [];

      for (const entry of pending) {
        const reserved = yield* input.store
          .reserveUserAsset(input.organizationId, assetId, 1)
          .pipe(Effect.result);

        if (Predicate.isTagged(reserved, "Failure") || !reserved.success) {
          const message = "No VPP licences are available for this app.";
          failedMessages.set(entry.user.id, message);
          result.failed.push({
            userId: entry.user.id,
            clientUserId: entry.clientUserId,
            message,
          });
          continue;
        }

        reservedPending.push(entry);
        reservedUserIds.add(entry.user.id);
      }

      const releaseReserved = (entry: { readonly user: VppUserRecord }) =>
        input.store.releaseUserAsset(input.organizationId, assetId, 1).pipe(
          Effect.tap(() =>
            Effect.sync(() => {
              reservedUserIds.delete(entry.user.id);
            }),
          ),
        );

      for (const batch of chunk(reservedPending, VPP_USER_ASSOCIATE_BATCH_SIZE)) {
        const associated = yield* client
          .associateAssets(token.contentToken, {
            adamId: assetId,
            pricingParam: asset.pricingParam ?? undefined,
            clientUserIds: batch.map((entry) => entry.clientUserId),
          })
          .pipe(Effect.result);

        if (Predicate.isTagged(associated, "Failure")) {
          const message = describeAppleError(associated.failure.message);

          for (const entry of batch) {
            yield* releaseReserved(entry);
            failedMessages.set(entry.user.id, message);
            result.failed.push({
              userId: entry.user.id,
              clientUserId: entry.clientUserId,
              message,
            });
          }

          continue;
        }

        const eventId = associated.success.eventId;

        // Apple accepts the association immediately and reports the outcome
        // asynchronously. PENDING is not failure: the reservation stays held
        // and the scheduled sync settles it from the event status or the
        // assignment list. Only a terminal failure releases the seat.
        if (!eventId) {
          for (const entry of batch)
            assignedUsers.push({
              user: entry.user,
              clientUserId: entry.clientUserId,
              eventId: undefined,
              reserved: true,
            });
          continue;
        }

        let settled = false;
        let pendingMessage = "Apple is still processing the user association.";

        for (let attempt = 0; attempt < 5 && !settled; attempt++) {
          const outcome = yield* client
            .getEventStatus(token.contentToken, eventId)
            .pipe(Effect.result);

          if (Predicate.isTagged(outcome, "Failure")) {
            pendingMessage = `Apple did not confirm the user association yet: ${describeAppleError(outcome.failure.message)}`;
            break;
          }

          const status = outcome.success;
          const eventStatus = status.eventStatus?.trim() ?? "";
          const normalised = eventStatus.toLowerCase();
          const failureByAccount = new Map(
            (status.failures ?? [])
              .filter(
                (failure) =>
                  failure.clientUserId !== undefined && failure.errorMessage !== undefined,
              )
              .map((failure) => [failure.clientUserId!, describeAppleError(failure.errorMessage!)]),
          );

          if (/fail|error|invalid|cancel|reject/.test(normalised)) {
            for (const entry of batch) {
              const message =
                failureByAccount.get(entry.clientUserId) ??
                `Apple rejected the user association (${eventStatus || "no status"}).`;

              yield* releaseReserved(entry);
              failedMessages.set(entry.user.id, message);
              result.failed.push({
                userId: entry.user.id,
                clientUserId: entry.clientUserId,
                message,
              });
            }

            settled = true;
            break;
          }

          if (/^(complete|completed)$/.test(normalised)) {
            const failedEntries = batch.filter((entry) => failureByAccount.has(entry.clientUserId));
            const succeededEntries = batch.filter(
              (entry) => !failureByAccount.has(entry.clientUserId),
            );

            for (const entry of failedEntries) {
              const message =
                failureByAccount.get(entry.clientUserId) ?? "Apple rejected the user association.";
              yield* releaseReserved(entry);
              failedMessages.set(entry.user.id, message);
              result.failed.push({
                userId: entry.user.id,
                clientUserId: entry.clientUserId,
                message,
              });
            }

            // numCompleted identifies a partial event. Without a per-account
            // success list, the remaining accounts stay pending rather than
            // being marked assigned on incomplete evidence.
            if (
              status.numCompleted !== undefined &&
              status.numCompleted < succeededEntries.length
            ) {
              for (const entry of succeededEntries)
                pendingUsers.push({
                  user: entry.user,
                  clientUserId: entry.clientUserId,
                  eventId,
                  message: `Apple completed ${status.numCompleted} of ${succeededEntries.length} user associations; the rest are still pending.`,
                });
            } else {
              for (const entry of succeededEntries)
                assignedUsers.push({
                  user: entry.user,
                  clientUserId: entry.clientUserId,
                  eventId,
                  reserved: true,
                });
            }

            settled = true;
            break;
          }

          if (!/pending|in.progress|processing|queued/.test(normalised)) {
            pendingMessage = normalised
              ? `Apple returned an unrecognised status for the user association (${eventStatus}).`
              : "Apple returned no status for the user association.";
            break;
          }

          if (attempt < 4) yield* Effect.sleep("200 millis");
        }

        if (!settled) {
          for (const entry of batch)
            pendingUsers.push({
              user: entry.user,
              clientUserId: entry.clientUserId,
              eventId,
              message: pendingMessage,
            });
        }
      }
    }

    let consumed = 0;

    for (const entry of assignedUsers) {
      const persisted = yield* persistUser({
        userId: entry.user.id,
        clientUserId: entry.clientUserId,
        state: "assigned",
        eventId: entry.eventId,
      });

      if (persisted) {
        persistedUserIds.add(entry.user.id);
        if (entry.reserved) consumed += 1;
        result.assigned.push({
          userId: entry.user.id,
          clientUserId: entry.clientUserId,
          adamId: assetId,
          eventId: entry.eventId,
        });
        continue;
      }

      if (entry.reserved) {
        yield* input.store.releaseUserAsset(input.organizationId, assetId, 1);
        reservedUserIds.delete(entry.user.id);
      }

      result.failed.push({
        userId: entry.user.id,
        clientUserId: entry.clientUserId,
        message: "The Apple assignment succeeded, but Mattrax could not record it.",
      });
    }

    for (const entry of pendingUsers) {
      const persisted = yield* persistUser({
        userId: entry.user.id,
        clientUserId: entry.clientUserId,
        state: "pending",
        eventId: entry.eventId,
        lastError: entry.message,
      });

      if (persisted) {
        persistedUserIds.add(entry.user.id);
        result.pending.push({
          userId: entry.user.id,
          clientUserId: entry.clientUserId,
          adamId: assetId,
          eventId: entry.eventId,
        });
        continue;
      }

      yield* input.store.releaseUserAsset(input.organizationId, assetId, 1);
      reservedUserIds.delete(entry.user.id);
      result.failed.push({
        userId: entry.user.id,
        clientUserId: entry.clientUserId,
        message: "Mattrax could not record the pending Apple assignment.",
      });
    }

    for (const [userId, message] of failedMessages) {
      const user = userById.get(userId);

      // A user id that did not resolve has no row to attach history to, and
      // the foreign key would reject it.
      if (!user) continue;

      yield* persistUser({
        userId,
        clientUserId: null,
        state: "failed",
        lastError: message,
      });
    }

    if (consumed > 0)
      // Reservations already reduced availableLicenses atomically. Only the
      // completed rows move from reserved to assigned.
      yield* input.store.incrementUserAssetAssigned(input.organizationId, assetId, consumed);

    return result;
  }).pipe(
    mapVppError,
    // A defect after Apple accepted an association must not strand the local
    // reservation. Rows already persisted keep their seat; only the rest go
    // back to the pool.
    Effect.onError(() =>
      Effect.gen(function* () {
        const unconsumed = [...reservedUserIds].filter((id) => !persistedUserIds.has(id)).length;

        if (unconsumed > 0)
          yield* input.store.releaseUserAsset(input.organizationId, input.adamId, unconsumed);
      }).pipe(Effect.catch(() => Effect.void)),
    ),
  );
};

/**
 * Return one user-assigned licence to the pool. Apple's disassociate removes
 * the association from the Apple Account; the local row stays as history.
 */
export const releaseVppUserLicence = (input: {
  readonly store: VppStore;
  readonly organizationId: string;
  readonly userId: string;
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

    const user = yield* input.store.findUser(input.organizationId, input.userId);

    if (!user)
      return yield* Effect.fail(fail("not_found", "Directory person not found in this tenant."));

    const asset = yield* findVppAsset(input.store, input.organizationId, input.adamId);

    if (!asset)
      return yield* Effect.fail(fail("not_found", "No VPP licence pool exists for this app."));

    if (!asset.revocable)
      return yield* Effect.fail(
        fail("conflict", "This VPP licence is irrevocable and cannot be returned to the pool."),
      );

    const assignment = yield* input.store.findUserAssignment(
      input.organizationId,
      user.id,
      input.adamId,
    );

    if (assignment?.state !== "assigned" && assignment?.state !== "pending")
      return yield* Effect.fail(
        fail("conflict", "This directory person has no active VPP licence assignment for the app."),
      );

    if (!assignment.clientUserId)
      return yield* Effect.fail(
        fail(
          "conflict",
          "This assignment has no stored Apple Account and cannot be disassociated. Release it from Apple Business Manager.",
        ),
      );

    const token = yield* openVppToken(input.authSecret, row.encryptedToken);

    if (token.expiresAt.getTime() <= Date.now())
      return yield* Effect.fail(fail("expired", "The Apps and Books token has expired."));

    // Claim the row before calling Apple. The conditional transition is what
    // keeps a sweep, a manual release and a SCIM delete from returning one
    // seat twice.
    const claimedState = yield* input.store.claimUserAssignmentRelease(
      input.organizationId,
      user.id,
      input.adamId,
    );

    if (!claimedState)
      return yield* Effect.fail(
        fail(
          "conflict",
          "This directory person already has a release in progress or no active VPP licence assignment for the app.",
        ),
      );

    const client = makeVppClient(input.config);

    const outcome = yield* client
      .disassociateAssets(token.contentToken, {
        adamId: input.adamId,
        pricingParam: asset.pricingParam ?? undefined,
        clientUserIds: [assignment.clientUserId],
      })
      .pipe(Effect.result);

    if (Predicate.isTagged(outcome, "Failure")) {
      yield* input.store.failUserAssignmentRelease(
        input.organizationId,
        user.id,
        input.adamId,
        claimedState,
        describeAppleError(outcome.failure.message),
      );

      return yield* Effect.fail(
        fail("upstream", describeAppleError(outcome.failure.message), outcome.failure),
      );
    }

    const completed = yield* input.store.completeUserAssignmentRelease(
      input.organizationId,
      user.id,
      input.adamId,
      claimedState,
      outcome.success.eventId ?? null,
    );

    if (!completed) {
      // Apple accepted the disassociation but the local transition lost a
      // race. Put the association back so the seat Apple thinks it revoked is
      // not silently different from the local row.
      yield* client
        .associateAssets(token.contentToken, {
          adamId: input.adamId,
          pricingParam: asset.pricingParam ?? undefined,
          clientUserIds: [assignment.clientUserId],
        })
        .pipe(Effect.catch(() => Effect.void));
      yield* input.store.failUserAssignmentRelease(
        input.organizationId,
        user.id,
        input.adamId,
        claimedState,
        "The local release could not be recorded after Apple accepted it.",
      );

      return yield* Effect.fail(
        fail(
          "upstream",
          "The local release could not be recorded after Apple accepted it. The association was restored.",
        ),
      );
    }

    return { released: true, eventId: outcome.success.eventId };
  }).pipe(mapVppError);

/**
 * Return seats held by directory people who have since been disabled.
 *
 * Directory sync disables a leaver rather than deleting the row, so this is
 * where a user licence is reclaimed without an operator opening each app. The
 * explicit release endpoint remains the immediate path.
 */
export type VppUserSeatRelease = {
  readonly userId: string;
  readonly adamId: string;
  readonly clientUserId: string | null;
};

export type VppUserSeatReleaseResult = {
  readonly released: number;
  readonly failed: number;
  readonly releasedAssignments: ReadonlyArray<VppUserSeatRelease>;
};

const releaseAssignments = (
  store: VppStore,
  organizationId: string,
  assignments: ReadonlyArray<VppUserAssignmentRecord>,
  authSecret: string | undefined,
  config: VppApiConfig | undefined,
): Effect.Effect<VppUserSeatReleaseResult, VppError> =>
  Effect.gen(function* () {
    if (assignments.length === 0) return { released: 0, failed: 0, releasedAssignments: [] };

    const releasedAssignments: Array<VppUserSeatRelease> = [];
    let failed = 0;

    // One at a time: every release moves the same asset counters, and a retry
    // must see the row the previous release wrote.
    for (const assignment of assignments) {
      const outcome = yield* releaseVppUserLicence({
        store,
        organizationId,
        userId: assignment.userId,
        adamId: assignment.adamId,
        authSecret,
        config,
      }).pipe(Effect.result);

      if (Predicate.isTagged(outcome, "Success"))
        releasedAssignments.push({
          userId: assignment.userId,
          adamId: assignment.adamId,
          clientUserId: assignment.clientUserId,
        });
      else failed += 1;
    }

    return { released: releasedAssignments.length, failed, releasedAssignments };
  }).pipe(mapVppError);

/** Disassociate one Apple Account without relying on a surviving local row. */
const releaseVppAccountLicence = (input: {
  readonly store: VppStore;
  readonly organizationId: string;
  readonly adamId: string;
  readonly clientUserId: string;
  readonly authSecret?: string;
  readonly config?: VppApiConfig;
}): Effect.Effect<{ readonly eventId?: string }, VppError> =>
  Effect.gen(function* () {
    const row = yield* input.store.loadTenant(input.organizationId);

    if (!row) return yield* Effect.fail(notConfigured());

    if (!input.authSecret)
      return yield* Effect.fail(
        fail("not_configured", "AUTH_SECRET is required to decrypt the Apps and Books token."),
      );

    const asset = yield* findVppAsset(input.store, input.organizationId, input.adamId);

    if (!asset)
      return yield* Effect.fail(fail("not_found", "No VPP licence pool exists for this app."));

    if (!asset.revocable)
      return yield* Effect.fail(
        fail("conflict", "This VPP licence is irrevocable and cannot be returned to the pool."),
      );

    const token = yield* openVppToken(input.authSecret, row.encryptedToken);

    if (token.expiresAt.getTime() <= Date.now())
      return yield* Effect.fail(fail("expired", "The Apps and Books token has expired."));

    const client = makeVppClient(input.config);
    const result = yield* client.disassociateAssets(token.contentToken, {
      adamId: input.adamId,
      pricingParam: asset.pricingParam ?? undefined,
      clientUserIds: [input.clientUserId],
    });

    return { eventId: result.eventId };
  }).pipe(mapVppError);

export type VppQueuedSeatReleaseResult = {
  readonly released: number;
  readonly failed: number;
  readonly releasedSeats: ReadonlyArray<
    VppUserSeatRelease & { readonly reason: "user-deleted" | "user-merged" }
  >;
};

/**
 * Retry seats queued when their directory row was deleted. A deleted row cannot
 * be looked up again, so the queue carries the Apple Account and the original
 * state; the adapter moves the counter exactly once when the queue row is
 * completed.
 */
export const releaseQueuedVppUserLicences = (input: {
  readonly store: VppStore;
  readonly organizationId: string;
  readonly authSecret?: string;
  readonly config?: VppApiConfig;
  readonly now?: Date;
}): Effect.Effect<VppQueuedSeatReleaseResult, VppError> =>
  Effect.gen(function* () {
    const pending = yield* input.store.listPendingUserSeatReleases(input.organizationId);

    if (pending.length === 0) return { released: 0, failed: 0, releasedSeats: [] };

    const claimedBefore = new Date((input.now ?? now()).getTime() - 10 * 60 * 1000);
    let released = 0;
    let failed = 0;
    const releasedSeats: Array<
      VppUserSeatRelease & { readonly reason: "user-deleted" | "user-merged" }
    > = [];

    for (const queued of pending) {
      const claimed = yield* input.store.claimUserSeatRelease(
        input.organizationId,
        queued.id,
        claimedBefore,
      );

      if (!claimed) continue;

      const outcome = yield* releaseVppAccountLicence({
        store: input.store,
        organizationId: input.organizationId,
        adamId: claimed.adamId,
        clientUserId: claimed.clientUserId,
        authSecret: input.authSecret,
        config: input.config,
      }).pipe(Effect.result);

      if (Predicate.isTagged(outcome, "Failure")) {
        yield* input.store.failUserSeatRelease(
          input.organizationId,
          claimed.id,
          outcome.failure.message,
        );
        failed += 1;
        continue;
      }

      const completed = yield* input.store.completeUserSeatRelease(
        input.organizationId,
        claimed.id,
      );

      if (completed) {
        released += 1;
        releasedSeats.push({
          userId: claimed.userId ?? "",
          adamId: claimed.adamId,
          clientUserId: claimed.clientUserId,
          reason: claimed.reason,
        });
      } else failed += 1;
    }

    return { released, failed, releasedSeats };
  }).pipe(mapVppError);

export const releaseInactiveVppUserLicences = (input: {
  readonly store: VppStore;
  readonly organizationId: string;
  readonly authSecret?: string;
  readonly config?: VppApiConfig;
}): Effect.Effect<VppUserSeatReleaseResult, VppError> =>
  Effect.gen(function* () {
    const assignments = yield* input.store.listInactiveUserAssignments(input.organizationId);

    return yield* releaseAssignments(
      input.store,
      input.organizationId,
      assignments,
      input.authSecret,
      input.config,
    );
  }).pipe(mapVppError);

/**
 * Return seats granted through a directory group after the person leaves every
 * granting group. Direct assignments have no scope groups and are never
 * reclaimed here; disable and delete have their own paths.
 */
export const releaseOutOfScopeVppUserLicences = (input: {
  readonly store: VppStore;
  readonly organizationId: string;
  readonly authSecret?: string;
  readonly config?: VppApiConfig;
  /** Two-sweep grace so a partial directory membership page is not trusted. */
  readonly graceMs?: number;
  readonly now?: Date;
}): Effect.Effect<VppUserSeatReleaseResult, VppError> =>
  Effect.gen(function* () {
    const active = yield* input.store.listActiveUserAssignments(input.organizationId);
    const scoped = active.filter(
      (assignment) =>
        (assignment.state === "assigned" || assignment.state === "pending") &&
        assignment.scopeGroupIds !== null &&
        assignment.scopeGroupIds !== undefined &&
        assignment.scopeGroupIds.length > 0,
    );

    if (scoped.length === 0) return { released: 0, failed: 0, releasedAssignments: [] };

    const memberships = yield* input.store.listUserGroupMemberships(input.organizationId, [
      ...new Set(scoped.map((assignment) => assignment.userId)),
    ]);
    const groupsByUser = new Map<string, Set<string>>();

    for (const membership of memberships) {
      const groups = groupsByUser.get(membership.userId) ?? new Set<string>();
      groups.add(membership.groupId);
      groupsByUser.set(membership.userId, groups);
    }

    const timestamp = input.now ?? now();
    const graceMs = input.graceMs ?? 24 * 60 * 60 * 1000;
    const orphaned: Array<VppUserAssignmentRecord> = [];

    for (const assignment of scoped) {
      const current = groupsByUser.get(assignment.userId) ?? new Set<string>();
      const inScope = assignment.scopeGroupIds!.some((groupId) => current.has(groupId));

      if (inScope) {
        // The person came back before the grace window elapsed; the next
        // missing page starts a fresh observation rather than using stale one.
        if (assignment.scopeMissingAt)
          yield* input.store.updateUserAssignment(
            input.organizationId,
            assignment.userId,
            assignment.adamId,
            { scopeMissingAt: null, updatedAt: timestamp },
          );
        continue;
      }

      if (!assignment.scopeMissingAt) {
        yield* input.store.updateUserAssignment(
          input.organizationId,
          assignment.userId,
          assignment.adamId,
          { scopeMissingAt: timestamp, updatedAt: timestamp },
        );
        continue;
      }

      if (timestamp.getTime() - assignment.scopeMissingAt.getTime() < graceMs) continue;

      orphaned.push(assignment);
    }

    return yield* releaseAssignments(
      input.store,
      input.organizationId,
      orphaned,
      input.authSecret,
      input.config,
    );
  }).pipe(mapVppError);

export type VppUserReconcileResult = {
  readonly assigned: number;
  readonly failed: number;
  readonly pending: number;
};

/**
 * Settle user assignments whose Apple event was still PENDING when the
 * interactive assign returned. The reservation stays held until Apple reports
 * a terminal outcome, so a later completion can never be double-spent.
 *
 * The event status is authoritative. If Apple's status endpoint cannot be
 * read, the assignment list is the fallback evidence: an account that appears
 * there is assigned; one that does not is left pending for the next run.
 */
export const reconcilePendingVppUserLicences = (input: {
  readonly store: VppStore;
  readonly organizationId: string;
  readonly authSecret?: string;
  readonly config?: VppApiConfig;
}): Effect.Effect<VppUserReconcileResult, VppError> =>
  Effect.gen(function* () {
    const pending = yield* input.store.listPendingUserAssignments(input.organizationId);

    if (pending.length === 0) return { assigned: 0, failed: 0, pending: 0 };

    const row = yield* input.store.loadTenant(input.organizationId);

    if (!row) return yield* Effect.fail(notConfigured());

    if (!input.authSecret)
      return yield* Effect.fail(
        fail("not_configured", "AUTH_SECRET is required to decrypt the Apps and Books token."),
      );

    const token = yield* openVppToken(input.authSecret, row.encryptedToken);

    if (token.expiresAt.getTime() <= Date.now())
      return yield* Effect.fail(fail("expired", "The Apps and Books token has expired."));

    const client = makeVppClient(input.config);
    let assigned = 0;
    let failed = 0;
    let stillPending = 0;

    const groups = new Map<string, Array<VppUserAssignmentRecord>>();
    for (const assignment of pending) {
      if (!assignment.eventId) {
        stillPending += 1;
        continue;
      }

      const key = `${assignment.adamId}\u0000${assignment.eventId}`;
      const group = groups.get(key) ?? [];
      group.push(assignment);
      groups.set(key, group);
    }

    const markAssigned = (assignment: VppUserAssignmentRecord) =>
      Effect.gen(function* () {
        yield* input.store.updateUserAssignment(
          input.organizationId,
          assignment.userId,
          assignment.adamId,
          {
            state: "assigned",
            lastError: null,
            eventId: assignment.eventId,
            updatedAt: now(),
          },
        );
        yield* input.store.incrementUserAssetAssigned(input.organizationId, assignment.adamId, 1);
        assigned += 1;
      });

    const markFailed = (assignment: VppUserAssignmentRecord, message: string) =>
      Effect.gen(function* () {
        yield* input.store.releaseUserAsset(input.organizationId, assignment.adamId, 1);
        yield* input.store.updateUserAssignment(
          input.organizationId,
          assignment.userId,
          assignment.adamId,
          {
            state: "failed",
            lastError: message,
            eventId: assignment.eventId,
            updatedAt: now(),
          },
        );
        failed += 1;
      });

    const leavePending = (assignment: VppUserAssignmentRecord, message: string) =>
      Effect.gen(function* () {
        yield* input.store.updateUserAssignment(
          input.organizationId,
          assignment.userId,
          assignment.adamId,
          { state: "pending", lastError: message, eventId: assignment.eventId, updatedAt: now() },
        );
        stillPending += 1;
      });

    for (const group of groups.values()) {
      const first = group[0]!;
      const outcome = yield* client
        .getEventStatus(token.contentToken, first.eventId!)
        .pipe(Effect.result);

      if (Predicate.isTagged(outcome, "Failure")) {
        const fallback = yield* client.listAssignments(token.contentToken).pipe(Effect.result);

        if (Predicate.isTagged(fallback, "Failure")) {
          for (const assignment of group)
            yield* leavePending(
              assignment,
              "Apple did not confirm the pending user association yet.",
            );
          continue;
        }

        const remote = new Set(
          fallback.success
            .filter((entry) => entry.adamId === first.adamId)
            .flatMap((entry) => (entry.clientUserId ? [entry.clientUserId] : [])),
        );

        for (const assignment of group) {
          if (assignment.clientUserId && remote.has(assignment.clientUserId))
            yield* markAssigned(assignment);
          else
            yield* leavePending(
              assignment,
              "The pending Apple user association is not visible yet.",
            );
        }

        continue;
      }

      const status = outcome.success;
      const eventStatus = status.eventStatus?.trim() ?? "";
      const normalised = eventStatus.toLowerCase();
      const failureByAccount = new Map(
        (status.failures ?? [])
          .filter(
            (failure) => failure.clientUserId !== undefined && failure.errorMessage !== undefined,
          )
          .map((failure) => [failure.clientUserId!, describeAppleError(failure.errorMessage!)]),
      );

      if (/fail|error|invalid|cancel|reject/.test(normalised)) {
        for (const assignment of group)
          yield* markFailed(
            assignment,
            failureByAccount.get(assignment.clientUserId ?? "") ??
              `Apple rejected the user association (${eventStatus || "no status"}).`,
          );
        continue;
      }

      if (/^(complete|completed)$/.test(normalised)) {
        const failedRows = group.filter(
          (assignment) =>
            assignment.clientUserId !== null && failureByAccount.has(assignment.clientUserId),
        );
        const successRows = group.filter((assignment) => !failedRows.includes(assignment));

        for (const assignment of failedRows)
          yield* markFailed(
            assignment,
            failureByAccount.get(assignment.clientUserId ?? "") ??
              "Apple rejected the user association.",
          );

        // A partial event leaves the unaccounted rows pending. Apple does not
        // name the completed accounts, so guessing would either release a held
        // seat or mark an unlicensed person assigned.
        if (status.numCompleted !== undefined && status.numCompleted < successRows.length) {
          for (const assignment of successRows)
            yield* leavePending(
              assignment,
              `Apple completed ${status.numCompleted} of ${successRows.length} user associations; the rest are still pending.`,
            );
        } else {
          for (const assignment of successRows) yield* markAssigned(assignment);
        }

        continue;
      }

      for (const assignment of group)
        yield* leavePending(
          assignment,
          normalised
            ? `Apple returned a non-terminal status for the user association (${eventStatus}).`
            : "Apple returned no status for the user association.",
        );
    }

    return { assigned, failed, pending: stillPending };
  }).pipe(mapVppError);

/** How often a configured Apps and Books token is refreshed automatically. */
export const VPP_SCHEDULED_SYNC_INTERVAL_MS = 24 * 60 * 60 * 1000;

export type ScheduledVppSyncResult = {
  readonly tenants: number;
  readonly synced: number;
  readonly failed: number;
  /** Seats returned by the sweep, for the host's audit trail. */
  readonly releasedUserSeats: ReadonlyArray<
    VppUserSeatRelease & {
      readonly organizationId: string;
      readonly reason: "disabled" | "out-of-scope" | "user-deleted" | "user-merged";
    }
  >;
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
    if (!input.authSecret) return { tenants: 0, synced: 0, failed: 0, releasedUserSeats: [] };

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

    // Settle events that were still PENDING at assign time before the asset
    // refresh overwrites the counters. This runs first so a completed event
    // moves its reservation to assigned; the sync then replaces both counters
    // with Apple's authoritative totals.
    for (const token of due)
      yield* reconcilePendingVppUserLicences({
        store: input.store,
        organizationId: token.organizationId,
        authSecret: input.authSecret,
        config: input.config,
      }).pipe(Effect.catch(() => Effect.void));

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

    // A disabled leaver or someone removed from every granting group must not
    // keep a seat forever. This runs after the asset refresh so revocability
    // and the token row are current; failures are left to the next scheduled
    // run and do not change the sync counts.
    const releasedUserSeats: Array<
      VppUserSeatRelease & {
        readonly organizationId: string;
        readonly reason: "disabled" | "out-of-scope" | "user-deleted" | "user-merged";
      }
    > = [];

    for (const token of due) {
      const queued = yield* releaseQueuedVppUserLicences({
        store: input.store,
        organizationId: token.organizationId,
        authSecret: input.authSecret,
        config: input.config,
        now,
      }).pipe(Effect.catch(() => Effect.succeed(undefined)));

      for (const seat of queued?.releasedSeats ?? [])
        releasedUserSeats.push({ ...seat, organizationId: token.organizationId });

      for (const [reason, release] of [
        ["disabled", releaseInactiveVppUserLicences],
        ["out-of-scope", releaseOutOfScopeVppUserLicences],
      ] as const) {
        const released = yield* release({
          store: input.store,
          organizationId: token.organizationId,
          authSecret: input.authSecret,
          config: input.config,
        }).pipe(Effect.catch(() => Effect.succeed(undefined)));

        for (const assignment of released?.releasedAssignments ?? [])
          releasedUserSeats.push({ ...assignment, organizationId: token.organizationId, reason });
      }
    }

    return {
      tenants: due.length,
      synced: outcomes.filter((outcome) => Predicate.isTagged(outcome, "Success")).length,
      failed: outcomes.filter((outcome) => Predicate.isTagged(outcome, "Failure")).length,
      releasedUserSeats,
    };
  });
