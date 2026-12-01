import { and, eq } from "drizzle-orm";
import { Effect } from "effect";
import { schema } from "@mattrax/enterprise-core";
import type { EnterpriseDb } from "@mattrax/enterprise-core";
import type { AbmStore } from "@mattrax/apple-business-manager";

/**
 * Drizzle adapter for the ABM persistence port.
 *
 * This is the only place the ABM reconciliation knows the tenant table names.
 * The package service supplies the Apple protocol and reconciliation rules; the
 * host supplies the schema.
 */

const now = () => new Date();

export const makeAbmStore = (db: EnterpriseDb): AbmStore => ({
  loadTenant: (organizationId) =>
    Effect.gen(function* () {
      return yield* db.query.appleBusinessManager.findFirst({ where: { organizationId } });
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
      const values: typeof schema.abmDevice.$inferInsert = {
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
      };

      yield* db.insert(schema.abmDevice).values(values);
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

  deviceIdsBySerial: (organizationId, serials) =>
    Effect.gen(function* () {
      const rows = yield* db
        .select()
        .from(schema.device)
        .where(eq(schema.device.organizationId, organizationId));

      const bySerial = new Map(
        rows.flatMap((row) => (row.serial ? ([[row.serial, row.id]] as const) : [])),
      );

      return new Map(
        serials.flatMap((serial) => {
          const deviceId = bySerial.get(serial);

          return deviceId ? ([[serial, deviceId]] as const) : [];
        }),
      );
    }),
});
