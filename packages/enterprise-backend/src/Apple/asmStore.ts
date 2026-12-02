import { and, eq } from "drizzle-orm";
import { Effect } from "effect";
import { schema } from "@mattrax/enterprise-core";
import type { EnterpriseDb } from "@mattrax/enterprise-core";
import type { AsmStore } from "@mattrax/apple-business-manager";

/**
 * Drizzle adapter for the ASM persistence port.
 *
 * The vendor package owns the Apple protocol and reconciliation rules; this
 * adapter is the only place ASM knows the tenant table names.
 */

const now = () => new Date();

export const makeAsmStore = (db: EnterpriseDb): AsmStore => ({
  loadTenant: (organizationId) =>
    Effect.gen(function* () {
      return yield* db.query.appleSchoolManager.findFirst({ where: { organizationId } });
    }),

  insertTenant: (organizationId, patch) =>
    Effect.gen(function* () {
      const timestamp = now();

      yield* db.insert(schema.appleSchoolManager).values({
        organizationId,
        status: "unconfigured",
        rosterStatus: "unconfigured",
        educationEnabled: false,
        ...patch,
        createdAt: timestamp,
        updatedAt: timestamp,
      });
    }),

  updateTenant: (organizationId, patch) =>
    Effect.gen(function* () {
      yield* db
        .update(schema.appleSchoolManager)
        .set({ ...patch, updatedAt: patch.updatedAt ?? now() })
        .where(eq(schema.appleSchoolManager.organizationId, organizationId));
    }),

  deleteTenant: (organizationId) =>
    Effect.gen(function* () {
      yield* db
        .delete(schema.appleSchoolManager)
        .where(eq(schema.appleSchoolManager.organizationId, organizationId));
      yield* db.delete(schema.asmDevice).where(eq(schema.asmDevice.organizationId, organizationId));
    }),

  listDevices: (organizationId) =>
    Effect.gen(function* () {
      return yield* db
        .select()
        .from(schema.asmDevice)
        .where(eq(schema.asmDevice.organizationId, organizationId));
    }),

  findDevice: (organizationId, serial) =>
    Effect.gen(function* () {
      return yield* db.query.asmDevice.findFirst({ where: { organizationId, serial } });
    }),

  insertDevice: (organizationId, device) =>
    Effect.gen(function* () {
      const values: typeof schema.asmDevice.$inferInsert = {
        organizationId,
        serial: device.serial,
        createdAt: device.createdAt,
        asmDeviceId: device.asmDeviceId ?? null,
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

      yield* db.insert(schema.asmDevice).values(values);
    }),

  updateDevice: (organizationId, serial, patch) =>
    Effect.gen(function* () {
      yield* db
        .update(schema.asmDevice)
        .set(patch)
        .where(
          and(eq(schema.asmDevice.organizationId, organizationId), eq(schema.asmDevice.serial, serial)),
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
