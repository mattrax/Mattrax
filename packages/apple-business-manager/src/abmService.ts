import { Effect, Predicate } from "effect";
import {
  AppleBusinessManagerError,
  describeAppleError,
  createAbmClient,
  openAbmCredential,
  parseAbmTokenUpload,
  parseAppleDate,
  sealAbmCredential,
} from "./appleBusinessManager.js";
import type { AppleApiConfig, AbmClient, AbmTokenUpload } from "./appleBusinessManager.js";
import type {
  AbmDeviceInsert,
  AbmDeviceRecord,
  AbmStore,
  AbmTenantPatch,
  AbmTenantRecord,
} from "./abmStore.js";

/**
 * Tenant-scoped Apple Business Manager operations.
 *
 * Apple HTTP lives in `appleBusinessManager.ts`; every row read and write goes
 * through the `AbmStore` port. The host supplies the adapter, so this module
 * has no Drizzle, schema or database dependency.
 */

const now = () => new Date();

const fail = (kind: AppleBusinessManagerError["kind"], message: string, cause?: unknown) =>
  new AppleBusinessManagerError({ kind, message, cause });

const notConfigured = () =>
  fail("not_configured", "Apple Business Manager is not configured for this tenant.");

const mapAppleError = <A, R>(effect: Effect.Effect<A, unknown, R>) =>
  effect.pipe(
    Effect.mapError((cause) =>
      cause instanceof AppleBusinessManagerError
        ? cause
        : fail("upstream", describeAppleError(cause), cause),
    ),
  );

export type AppleBusinessManagerRow = AbmTenantRecord;

export type AbmDeviceRow = AbmDeviceRecord;

export const loadAppleBusinessManager = (
  store: AbmStore,
  organizationId: string,
): Effect.Effect<AbmTenantRecord | undefined, unknown> => store.loadTenant(organizationId);

const iso = (value: Date | null | undefined) =>
  value == null ? null : (value instanceof Date ? value : new Date(value)).toISOString();

/**
 * Rows per mirrored write. A chunk is one multi-row statement plus its
 * checkpoint, which keeps a large inventory's round trips bounded without
 * holding a transaction open for the whole listing.
 */
const SYNC_CHUNK_SIZE = 200;

const chunk = <T>(values: ReadonlyArray<T>, size: number): T[][] => {
  const chunks: T[][] = [];

  for (let index = 0; index < values.length; index += size)
    chunks.push(values.slice(index, index + size));

  return chunks;
};

/**
 * Identify the inventory a checkpoint belongs to. The digest covers every
 * remote serial, so a listing that changed between attempts cannot resume into
 * the wrong chunk.
 */
const inventoryFingerprint = (serials: ReadonlyArray<string>) =>
  Effect.promise(async () => {
    const digest = await crypto.subtle.digest(
      "SHA-256",
      new TextEncoder().encode(serials.join("\n")),
    );

    return Array.from(new Uint8Array(digest), (byte) => byte.toString(16).padStart(2, "0")).join(
      "",
    );
  });

const OS_BY_FAMILY = {
  Mac: "macOS",
  iPhone: "iOS",
  iPad: "iPadOS",
  iPod: "iOS",
  AppleTV: "tvOS",
  Watch: "watchOS",
  Vision: "visionOS",
} satisfies Record<string, string>;

const OS_FAMILY = new Map(Object.entries(OS_BY_FAMILY));

export type AppleBusinessManagerInfo = {
  readonly configured: boolean;
  readonly status: AbmTenantRecord["status"];
  readonly credentialType: AbmTenantRecord["credentialType"] | null;
  readonly appleOrgId: string | null;
  readonly appleOrgName: string | null;
  readonly tokenExpiresAt: string | null;
  readonly mdmServerId: string | null;
  readonly profileUuid: string | null;
  /** Stable ADE enrollment URL; registered as the ADE profile's `url`. */
  readonly enrollmentUrl: string | null;
  readonly lastSyncedAt: string | null;
  readonly lastError: string | null;
  readonly deviceCount: number;
  readonly assignedCount: number;
  readonly createdAt: string | null;
  readonly updatedAt: string | null;
};

export const appleBusinessManagerInfo = (
  store: AbmStore,
  organizationId: string,
  origin?: string,
): Effect.Effect<AppleBusinessManagerInfo, AppleBusinessManagerError> =>
  Effect.gen(function* () {
    const row = yield* store.loadTenant(organizationId);
    const devices = yield* store.listDevices(organizationId);

    return {
      configured: Boolean(row),
      status: row?.status ?? "unconfigured",
      credentialType: row?.credentialType ?? null,
      appleOrgId: row?.appleOrgId ?? null,
      appleOrgName: row?.appleOrgName ?? null,
      tokenExpiresAt: iso(row?.tokenExpiry ?? null),
      mdmServerId: row?.mdmServerId ?? null,
      profileUuid: row?.profileUuid ?? null,
      enrollmentUrl: origin ? `${origin.replace(/\/+$/, "")}/api/v1/abm/ade/enroll` : null,
      lastSyncedAt: iso(row?.lastSyncedAt ?? null),
      lastError: row?.lastError ?? null,
      deviceCount: devices.length,
      assignedCount: devices.filter(
        (device) => device.enrollmentState === "ASSIGNED" && device.profileStatus !== "removed",
      ).length,
      createdAt: iso(row?.createdAt ?? null),
      updatedAt: iso(row?.updatedAt ?? null),
    };
  }).pipe(mapAppleError);

const writeTenant = (
  store: AbmStore,
  organizationId: string,
  patch: AbmTenantPatch,
  existing: AbmTenantRecord | undefined,
) =>
  existing ? store.updateTenant(organizationId, patch) : store.insertTenant(organizationId, patch);

export const saveAppleBusinessManagerToken = (input: {
  readonly store: AbmStore;
  readonly organizationId: string;
  readonly authSecret?: string;
  readonly upload: AbmTokenUpload;
  readonly config?: AppleApiConfig;
}): Effect.Effect<AppleBusinessManagerInfo, AppleBusinessManagerError> =>
  Effect.gen(function* () {
    if (!input.authSecret)
      return yield* Effect.fail(
        fail(
          "not_configured",
          "AUTH_SECRET is required to store Apple Business Manager credentials.",
        ),
      );

    const credential = yield* parseAbmTokenUpload(input.upload);

    const sealed = yield* Effect.tryPromise({
      try: () => sealAbmCredential(input.authSecret!, credential),
      catch: (cause) => fail("upstream", "Could not seal the Apple credential.", cause),
    });

    const existing = yield* input.store.loadTenant(input.organizationId);
    const profileUuid = existing?.profileUuid ?? crypto.randomUUID();

    const appleOrgId =
      credential.kind === "abm_api"
        ? (credential.orgId ?? existing?.appleOrgId ?? null)
        : credential.orgId;

    const appleOrgName =
      credential.kind === "abm_api"
        ? (credential.orgName ?? existing?.appleOrgName ?? null)
        : credential.orgName;

    const tokenExpiry = credential.expiresAt ?? null;

    yield* writeTenant(
      input.store,
      input.organizationId,
      {
        credentialType: credential.kind,
        encryptedToken: sealed,
        tokenExpiry,
        appleOrgId,
        appleOrgName,
        profileUuid,
        status: "active",
        lastError: null,
        updatedAt: now(),
      },
      existing,
    );

    // Validate the OAuth credential immediately. A stored but rejected key is
    // reported as an error state (and to the caller) rather than pretending
    // sync will work later.
    if (credential.kind === "abm_api") {
      const client = createAbmClient(input.config, credential.scope);

      const validation = yield* client.exchangeAccessToken(credential).pipe(Effect.result);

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
    }

    return yield* appleBusinessManagerInfo(input.store, input.organizationId);
  }).pipe(mapAppleError);

export const clearAppleBusinessManagerToken = (input: {
  readonly store: AbmStore;
  readonly organizationId: string;
}): Effect.Effect<void, AppleBusinessManagerError> =>
  Effect.gen(function* () {
    yield* input.store.deleteTenant(input.organizationId);
  }).pipe(mapAppleError);

export const syncAppleBusinessManagerDevices = (input: {
  readonly store: AbmStore;
  readonly organizationId: string;
  readonly authSecret?: string;
  readonly config?: AppleApiConfig;
}): Effect.Effect<
  {
    readonly devices: number;
    readonly assigned: number;
    readonly unassigned: number;
    readonly removed: number;
    readonly lastSyncedAt: string;
  },
  AppleBusinessManagerError
> =>
  Effect.gen(function* () {
    const row = yield* input.store.loadTenant(input.organizationId);

    if (!row) return yield* Effect.fail(notConfigured());

    if (!input.authSecret)
      return yield* Effect.fail(
        fail(
          "not_configured",
          "AUTH_SECRET is required to decrypt the Apple Business Manager credential.",
        ),
      );

    const credential = yield* openAbmCredential(input.authSecret!, row.encryptedToken);

    if (credential.kind === "legacy_dep")
      return yield* Effect.fail(
        fail(
          "not_configured",
          "This tenant uses a legacy DEP .p7m server token. Mattrax syncs devices through the Apple Business API; create an API account in Apple Business Manager and upload its private key with the Client ID and Key ID.",
        ),
      );

    if (credential.expiresAt && credential.expiresAt.getTime() <= Date.now())
      return yield* Effect.fail(
        fail("expired", "The Apple Business Manager credential has expired."),
      );

    const client = createAbmClient(input.config, credential.scope);

    const token = yield* client.exchangeAccessToken(credential);

    const remote = yield* client.listOrgDevices(token.accessToken);

    const local = yield* input.store.listDevices(input.organizationId);

    const localBySerial = new Map(local.map((device) => [device.serial, device]));
    const remoteSerials = new Set(remote.map((device) => device.serialNumber));

    const deviceIds = yield* input.store.deviceIdsBySerial(
      input.organizationId,
      remote.map((device) => device.serialNumber),
    );

    // Apply the inventory in a deterministic order so a checkpoint identifies
    // the same prefix of devices across runs even though Apple's page order is
    // not guaranteed to repeat.
    const sorted = [...remote].sort((left, right) =>
      left.serialNumber.localeCompare(right.serialNumber),
    );

    let assigned = 0;
    let unassigned = 0;

    const deviceRows: Array<AbmDeviceInsert> = sorted.map((device) => {
      const existing = localBySerial.get(device.serialNumber);
      const isAssigned = device.status === "ASSIGNED";

      if (isAssigned) assigned++;
      else unassigned++;

      return {
        serial: device.serialNumber,
        abmDeviceId: device.id,
        model: device.model ?? null,
        deviceFamily: device.productFamily ?? null,
        os: device.productFamily ? (OS_FAMILY.get(device.productFamily) ?? null) : null,
        profileStatus: isAssigned ? "assigned" : "unassigned",
        enrollmentState: isAssigned ? "ASSIGNED" : "UNASSIGNED",
        assignedProfileUuid: isAssigned ? (existing?.assignedProfileUuid ?? row.profileUuid) : null,
        assignedServerId: isAssigned ? (existing?.assignedServerId ?? null) : null,
        deviceId: deviceIds.get(device.serialNumber) ?? existing?.deviceId ?? null,
        lastSeenAt: parseAppleDate(device.updatedDateTime) ?? now(),
        raw: device.raw,
        createdAt: existing?.createdAt ?? now(),
        updatedAt: now(),
      };
    });

    const chunks = chunk(deviceRows, SYNC_CHUNK_SIZE);

    const fingerprint = yield* inventoryFingerprint(sorted.map((device) => device.serialNumber));

    // A checkpoint is only meaningful for the inventory it was written for. A
    // changed listing (a device added or removed mid-sync) starts again from
    // the first chunk, because the chunk a device belongs to may have moved.
    const checkpoint = row.syncCheckpoint;
    const resumeFrom =
      checkpoint && checkpoint.fingerprint === fingerprint
        ? Math.min(checkpoint.completed, chunks.length)
        : 0;

    for (let index = resumeFrom; index < chunks.length; index++) {
      // The chunk and the checkpoint commit together, so a failed write never
      // marks work as done. Replaying a chunk upserts the same rows.
      yield* input.store.writeDeviceChunk(input.organizationId, chunks[index]!, {
        fingerprint,
        completed: index + 1,
      });
    }

    // Removed devices are a set difference computed in memory and applied with
    // one statement instead of one write per device.
    const stale = local.filter(
      (device) => !remoteSerials.has(device.serial) && device.enrollmentState !== "REMOVED",
    );

    if (stale.length > 0)
      yield* input.store.markDevicesRemoved(
        input.organizationId,
        stale.map((device) => device.serial),
      );

    const removed = stale.length;

    const result = { devices: remote.length, assigned, unassigned, removed };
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
            lastError: describeAppleError(
              error instanceof AppleBusinessManagerError ? error.message : error,
            ),
            updatedAt: now(),
          });
        }).pipe(Effect.catch(() => Effect.void));

        return yield* Effect.fail(error);
      }),
    ),
    mapAppleError,
  );

type EnsureMdmServerInput = {
  existingId: string | null;
  serverName: string;
  certificatePem?: string;
};

type AssignedAppleDevice = {
  serial: string;
  mdmServerId: string;
  activityId?: string;
};

const ensureMdmServer = (
  client: AbmClient,
  accessToken: string,
  input: {
    readonly existingId: string | null;
    readonly serverName: string;
    readonly certificatePem?: string;
  },
): Effect.Effect<string, AppleBusinessManagerError> =>
  Effect.gen(function* () {
    if (input.existingId) return input.existingId;

    const servers = yield* client.listMdmServers(accessToken);
    const match = servers.find((server) => server.serverName === input.serverName);

    if (match) return match.id;

    if (!input.certificatePem)
      return yield* Effect.fail(
        fail(
          "not_configured",
          "An Apple push certificate is required to create the ABM device management service. Upload APNs first.",
        ),
      );

    const created = yield* client.createMdmServer(accessToken, {
      serverName: input.serverName,
      certificatePem: input.certificatePem,
    });

    return created.id;
  });

export const assignAppleBusinessManagerDevice = (input: {
  readonly store: AbmStore;
  readonly organizationId: string;
  readonly serial: string;
  readonly authSecret?: string;
  readonly config?: AppleApiConfig;
  readonly serverName: string;
  readonly certificatePem?: string;
}): Effect.Effect<
  { readonly serial: string; readonly mdmServerId: string; readonly activityId?: string },
  AppleBusinessManagerError
> =>
  Effect.gen(function* () {
    const row = yield* input.store.loadTenant(input.organizationId);

    if (!row) return yield* Effect.fail(notConfigured());

    if (!input.authSecret)
      return yield* Effect.fail(
        fail(
          "not_configured",
          "AUTH_SECRET is required to decrypt the Apple Business Manager credential.",
        ),
      );

    const credential = yield* openAbmCredential(input.authSecret!, row.encryptedToken);

    if (credential.kind === "legacy_dep")
      return yield* Effect.fail(
        fail(
          "not_configured",
          "Legacy DEP tokens cannot assign devices through the Apple Business API. Create an API account and re-upload its key.",
        ),
      );

    const device = yield* input.store.findDevice(input.organizationId, input.serial);

    if (!device)
      return yield* Effect.fail(
        fail(
          "not_found",
          "This serial is not in the tenant's ABM inventory. Run an ABM sync first.",
        ),
      );

    if (device.enrollmentState === "REMOVED")
      return yield* Effect.fail(
        fail("conflict", "Apple has removed this device from the organization."),
      );

    const client = createAbmClient(input.config, credential.scope);

    const result = yield* Effect.gen(function* () {
      const token = yield* client.exchangeAccessToken(credential);

      const serverInput: EnsureMdmServerInput = {
        existingId: row.mdmServerId,
        serverName: input.serverName,
      };

      if (input.certificatePem) serverInput.certificatePem = input.certificatePem;

      const mdmServerId = yield* ensureMdmServer(client, token.accessToken, serverInput);

      const activity = yield* client.assignDevices(token.accessToken, {
        mdmServerId,
        deviceIds: [device.abmDeviceId ?? device.serial],
      });

      return { mdmServerId, activity };
    });

    const profileUuid = row.profileUuid ?? crypto.randomUUID();
    yield* input.store.updateTenant(input.organizationId, {
      mdmServerId: result.mdmServerId,
      profileUuid,
      updatedAt: now(),
    });
    yield* input.store.updateDevice(input.organizationId, input.serial, {
      enrollmentState: "ASSIGNED",
      profileStatus: "assigned",
      assignedServerId: result.mdmServerId,
      assignedProfileUuid: profileUuid,
      updatedAt: now(),
    });

    const assignment: AssignedAppleDevice = {
      serial: input.serial,
      mdmServerId: result.mdmServerId,
    };

    if (result.activity.activityId) assignment.activityId = result.activity.activityId;

    return assignment;
  }).pipe(mapAppleError);
