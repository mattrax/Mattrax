import { and, eq, inArray, ne, sql } from "drizzle-orm";
import { Effect } from "effect";
import { schema } from "@mattrax/enterprise-core";
import type { EnterpriseDb } from "@mattrax/enterprise-core";
import type { AbmDeviceInsert, AbmStore, AbmSyncCheckpoint } from "@mattrax/apple-business-manager";

/**
 * Drizzle adapter for the ABM persistence port.
 *
 * This is the only place the ABM reconciliation knows the tenant table names.
 * The package service supplies the Apple protocol and reconciliation rules; the
 * host supplies the schema.
 */

const now = () => new Date();

/** Rows per tenant-scoped IN list; well under MySQL's placeholder limit. */
const REMOVED_CHUNK_SIZE = 1_000;

/**
 * The checkpoint column is untyped JSON, so a row written by another version
 * is ignored instead of being trusted as this shape.
 */
const syncCheckpoint = (value: unknown): AbmSyncCheckpoint | null => {
  if (!value || typeof value !== "object") return null;

  const record = value as { readonly fingerprint?: unknown; readonly completed?: unknown };

  return typeof record.fingerprint === "string" &&
    typeof record.completed === "number" &&
    Number.isInteger(record.completed) &&
    record.completed >= 0
    ? { fingerprint: record.fingerprint, completed: record.completed }
    : null;
};

const deviceValues = (organizationId: string, device: AbmDeviceInsert) => ({
  organizationId,
  serial: device.serial,
  createdAt: device.createdAt,
  abmDeviceId: device.abmDeviceId ?? null,
  model: device.model ?? null,
  deviceFamily: device.deviceFamily ?? null,
  os: device.os ?? null,
  profileStatus: device.profileStatus ?? "unknown",
  assignedProfileUuid: device.assignedProfileUuid ?? null,
  enrollmentState: device.enrollmentState ?? "UNASSIGNED",
  assignedServerId: device.assignedServerId ?? null,
  deviceId: device.deviceId ?? null,
  lastSeenAt: device.lastSeenAt ?? null,
  raw: device.raw ?? null,
  updatedAt: device.updatedAt ?? device.createdAt,
});

export const makeAbmStore = (db: EnterpriseDb): AbmStore => ({
  loadTenant: (organizationId) =>
    Effect.gen(function* () {
      const row = yield* db.query.appleBusinessManager.findFirst({ where: { organizationId } });

      return row ? { ...row, syncCheckpoint: syncCheckpoint(row.syncCheckpoint) } : undefined;
    }),

  insertTenant: (organizationId, patch) =>
    Effect.gen(function* () {
      const timestamp = now();

      yield* db.insert(schema.appleBusinessManager).values({
        organizationId,
        credentialType: "abm_api",
        encryptedToken: "",
        status: "unconfigured",
        ...patch,
        createdAt: timestamp,
        updatedAt: timestamp,
      });
    }),

  updateTenant: (organizationId, patch) =>
    Effect.gen(function* () {
      yield* db
        .update(schema.appleBusinessManager)
        .set({ ...patch, updatedAt: patch.updatedAt ?? now() })
        .where(eq(schema.appleBusinessManager.organizationId, organizationId));
    }),

  deleteTenant: (organizationId) =>
    Effect.gen(function* () {
      yield* db
        .delete(schema.appleBusinessManager)
        .where(eq(schema.appleBusinessManager.organizationId, organizationId));
      yield* db.delete(schema.abmDevice).where(eq(schema.abmDevice.organizationId, organizationId));
    }),

  listDevices: (organizationId) =>
    Effect.gen(function* () {
      return yield* db
        .select()
        .from(schema.abmDevice)
        .where(eq(schema.abmDevice.organizationId, organizationId));
    }),

  findDevice: (organizationId, serial) =>
    Effect.gen(function* () {
      return yield* db.query.abmDevice.findFirst({ where: { organizationId, serial } });
    }),

  insertDevice: (organizationId, device) =>
    Effect.gen(function* () {
      yield* db.insert(schema.abmDevice).values(deviceValues(organizationId, device));
    }),

  updateDevice: (organizationId, serial, patch) =>
    Effect.gen(function* () {
      yield* db
        .update(schema.abmDevice)
        .set(patch)
        .where(
          and(
            eq(schema.abmDevice.organizationId, organizationId),
            eq(schema.abmDevice.serial, serial),
          ),
        );
    }),

  writeDeviceChunk: (organizationId, devices, checkpoint) =>
    Effect.gen(function* () {
      if (devices.length === 0) return;

      const timestamp = now();

      yield* db.transaction((tx) =>
        Effect.gen(function* () {
          // One statement per chunk. MySQL checks the tenant-scoped serial key,
          // so an existing device is updated in place and a new one inserted;
          // createdAt keeps the row's original value on update.
          yield* tx
            .insert(schema.abmDevice)
            .values(devices.map((device) => deviceValues(organizationId, device)))
            .onDuplicateKeyUpdate({
              set: {
                abmDeviceId: sql`values(${schema.abmDevice.abmDeviceId})`,
                model: sql`values(${schema.abmDevice.model})`,
                deviceFamily: sql`values(${schema.abmDevice.deviceFamily})`,
                os: sql`values(${schema.abmDevice.os})`,
                profileStatus: sql`values(${schema.abmDevice.profileStatus})`,
                assignedProfileUuid: sql`values(${schema.abmDevice.assignedProfileUuid})`,
                enrollmentState: sql`values(${schema.abmDevice.enrollmentState})`,
                assignedServerId: sql`values(${schema.abmDevice.assignedServerId})`,
                deviceId: sql`values(${schema.abmDevice.deviceId})`,
                lastSeenAt: sql`values(${schema.abmDevice.lastSeenAt})`,
                raw: sql`values(${schema.abmDevice.raw})`,
                updatedAt: sql`values(${schema.abmDevice.updatedAt})`,
              },
            });

          // The checkpoint commits with the chunk, so a failure cannot claim
          // rows were written when they rolled back.
          yield* tx
            .update(schema.appleBusinessManager)
            .set({ syncCheckpoint: checkpoint, updatedAt: timestamp })
            .where(eq(schema.appleBusinessManager.organizationId, organizationId));
        }),
      );
    }),

  markDevicesRemoved: (organizationId, serials) =>
    Effect.gen(function* () {
      for (let index = 0; index < serials.length; index += REMOVED_CHUNK_SIZE) {
        const batch = serials.slice(index, index + REMOVED_CHUNK_SIZE);
        const timestamp = now();

        yield* db
          .update(schema.abmDevice)
          .set({
            profileStatus: "removed",
            enrollmentState: "REMOVED",
            assignedProfileUuid: null,
            updatedAt: timestamp,
          })
          .where(
            and(
              eq(schema.abmDevice.organizationId, organizationId),
              inArray(schema.abmDevice.serial, batch),
              // Match the reconciliation rule: a device already reported as
              // removed is not rewritten on every sync.
              ne(schema.abmDevice.enrollmentState, "REMOVED"),
            ),
          );
      }
    }),

  deviceIdsBySerial: (organizationId, serials) =>
    Effect.gen(function* () {
      const requested = [...new Set(serials)];
      const bySerial = new Map<string, string>();

      // Read only the requested serials; a tenant's whole device table is not
      // needed to link one inventory page.
      for (let index = 0; index < requested.length; index += REMOVED_CHUNK_SIZE) {
        const batch = requested.slice(index, index + REMOVED_CHUNK_SIZE);

        const rows = yield* db
          .select({ serial: schema.device.serial, id: schema.device.id })
          .from(schema.device)
          .where(
            and(
              eq(schema.device.organizationId, organizationId),
              inArray(schema.device.serial, batch),
            ),
          );

        for (const row of rows) if (row.serial) bySerial.set(row.serial, row.id);
      }

      return new Map(
        requested.flatMap((serial) => {
          const deviceId = bySerial.get(serial);

          return deviceId ? ([[serial, deviceId]] as const) : [];
        }),
      );
    }),
});
