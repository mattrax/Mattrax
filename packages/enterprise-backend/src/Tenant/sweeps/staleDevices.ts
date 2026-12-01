import { and, asc, eq, inArray, lt } from "drizzle-orm";
import { Effect, Schema } from "effect";
import type { HttpClient } from "effect/http";
import { Db } from "@mattrax/enterprise-core";
import { SYSTEM_AUDIT_ACTIONS, dispatchWebhookEvent, writeSystemAudit } from "@mattrax/mdm-core";
import type { WebhookDeliveryOptions } from "@mattrax/mdm-core";
import { schema as s } from "../../schema.ts";
import { DAY_MS, MAINTENANCE_DELETE_BATCH_SIZE } from "./shared.ts";

export type StaleDeviceSweepOptions = {
  /** Injectable clock for tests. Defaults to `new Date()`. */
  readonly now?: Date;
  /** Devices not seen for this many days are marked unenrolled. Defaults to 30. */
  readonly staleDeviceDays?: number;
  /** Application secret needed to sign webhook events. */
  readonly webhookAuthSecret?: string;
};

export type StaleDeviceSweepResult = {
  readonly staleDevices: number;
};

/**
 * Mark enrolled devices that have not checked in for the configured window as
 * unenrolled.
 *
 * Unenrolling (rather than deleting) keeps inventory and audit history intact
 * and lets an operator re-enrol. Devices are claimed in bounded, indexed
 * batches so a large fleet never becomes one in-memory array or one long lock
 * hold. Each transition is also dispatched as a `device.unenrolled` webhook.
 */
export const runStaleDeviceSweep = (
  options: StaleDeviceSweepOptions = {},
): Effect.Effect<StaleDeviceSweepResult, unknown, Db | HttpClient.HttpClient> =>
  Effect.gen(function* () {
    const db = yield* Db;
    const now = options.now ?? new Date();
    const staleDeviceDays = options.staleDeviceDays ?? 30;
    const result = { staleDevices: 0 };

    if (staleDeviceDays <= 0) return result;

    const staleCutoff = new Date(now.getTime() - staleDeviceDays * DAY_MS);

    while (true) {
      const staleDevices = yield* db.transaction((tx) =>
        Effect.gen(function* () {
          const rows = yield* tx
            .select({ id: s.device.id, organizationId: s.device.organizationId })
            .from(s.device)
            .where(and(eq(s.device.status, "enrolled"), lt(s.device.lastSeenAt, staleCutoff)))
            .orderBy(asc(s.device.lastSeenAt), asc(s.device.id))
            .limit(MAINTENANCE_DELETE_BATCH_SIZE)
            .for("update");

          if (rows.length === 0) return [];

          yield* tx
            .update(s.device)
            .set({ status: "unenrolled" })
            .where(
              and(
                eq(s.device.status, "enrolled"),
                lt(s.device.lastSeenAt, staleCutoff),
                inArray(
                  s.device.id,
                  rows.map((row) => row.id),
                ),
              ),
            );

          return rows.map((row) =>
            Schema.decodeUnknownSync(
              Schema.Struct({ id: Schema.String, organizationId: Schema.String }),
            )(row),
          );
        }),
      );

      if (staleDevices.length === 0) break;

      result.staleDevices += staleDevices.length;
      // Staleness is a real unenrollment transition, so it records the same
      // tenant audit row as every other unenrollment path. This is independent
      // of webhook configuration: the device activity timeline is derived from
      // audit rows, and a delivery is not a record of the transition.
      yield* Effect.forEach(
        staleDevices,
        (device) =>
          writeSystemAudit(
            db,
            {
              organizationId: device.organizationId,
              action: SYSTEM_AUDIT_ACTIONS.deviceUnenrolled,
              targetType: "device",
              targetId: device.id,
              deviceId: device.id,
              metadata: { reason: "stale" },
            },
            { now },
          ),
        { concurrency: 4, discard: true },
      );

      // Dispatch is bounded and never fails maintenance.
      yield* Effect.forEach(
        staleDevices,
        (device) =>
          dispatchWebhookEvent(
            db,
            {
              organizationId: device.organizationId,
              type: "device.unenrolled",
              data: {
                reason: "stale",
                targetType: "device",
                targetId: device.id,
              },
            },
            {
              now,
              authSecret: options.webhookAuthSecret,
            } satisfies WebhookDeliveryOptions,
          ),
        { concurrency: 4, discard: true },
      );

      if (staleDevices.length < MAINTENANCE_DELETE_BATCH_SIZE) break;
    }

    return result;
  });
