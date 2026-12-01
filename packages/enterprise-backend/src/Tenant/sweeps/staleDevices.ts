import { and, asc, eq, inArray, lt } from "drizzle-orm";
import { Effect, Schema } from "effect";
import type { HttpClient } from "effect/http";
import { Db } from "@mattrax/enterprise-core";
import {
  SYSTEM_AUDIT_ACTIONS,
  dispatchWebhookEvent,
  publishRealtimeEvent,
  systemAuditId,
  systemAuditValues,
} from "@mattrax/mdm-core";
import type {
  WebhookDeliveryOptions,
  WebhookDestinationPolicyService,
} from "@mattrax/mdm-core";
import { schema as s } from "../../schema.ts";
import { DAY_MS, MAINTENANCE_DELETE_BATCH_SIZE } from "./shared.ts";

export type StaleDeviceSweepOptions = {
  /** Injectable clock for tests. Defaults to `new Date()`. */
  readonly now?: Date;
  /** Devices not seen for this many days are marked unenrolled. Defaults to 30. */
  readonly staleDeviceDays?: number;
  /** Application secret needed to sign webhook events. */
  readonly webhookAuthSecret?: string;
  /** Resolved-address policy shared with the deployment's webhook delivery. */
  readonly webhookDestination?: WebhookDestinationPolicyService;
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

          // The audit rows commit with the status flip. Writing them after the
          // transaction would leave a crash window in which the devices are no
          // longer enrolled and no later sweep re-emits the transition.
          for (const row of rows)
            yield* tx.insert(s.auditLog).values({
              id: systemAuditId(),
              ...systemAuditValues(
                {
                  organizationId: row.organizationId,
                  action: SYSTEM_AUDIT_ACTIONS.deviceUnenrolled,
                  targetType: "device",
                  targetId: row.id,
                  deviceId: row.id,
                  metadata: { reason: "stale" },
                },
                { createdAt: now },
              ),
            });

          return rows.map((row) =>
            Schema.decodeUnknownSync(
              Schema.Struct({ id: Schema.String, organizationId: Schema.String }),
            )(row),
          );
        }),
      );

      if (staleDevices.length === 0) break;

      result.staleDevices += staleDevices.length;
      // The audit row is the record and is already committed with the status
      // flip. The realtime notification is a dashboard hint and the webhook is
      // a customer notification, so both stay best-effort after the commit.
      yield* Effect.forEach(
        staleDevices,
        (device) =>
          Effect.gen(function* () {
            yield* publishRealtimeEvent(db, {
              organizationId: device.organizationId,
              action: SYSTEM_AUDIT_ACTIONS.deviceUnenrolled,
              deviceId: device.id,
              now,
            });

            yield* dispatchWebhookEvent(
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
                destination: options.webhookDestination,
              } satisfies WebhookDeliveryOptions,
            );
          }),
        { concurrency: 4, discard: true },
      );

      if (staleDevices.length < MAINTENANCE_DELETE_BATCH_SIZE) break;
    }

    return result;
  });
