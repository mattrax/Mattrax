import { Cause, Effect, Option, Schema } from "effect";
import { and, eq, gte, inArray } from "drizzle-orm";
import { Db, schema as s } from "@mattrax/enterprise-core";
import {
  SYSTEM_AUDIT_ACTIONS,
  dispatchWebhookEvent,
  systemAuditId,
  systemAuditValues,
} from "@mattrax/mdm-core";
import type { WebhookDeliveryOptions } from "@mattrax/mdm-core";
import type { HttpClient } from "effect/http";
import type { LicenceComplianceRow } from "@mattrax/enterprise-domain";
import { loadSoftwareComplianceReport } from "../../Software/complianceReport.ts";

/**
 * Software licence compliance alerts.
 *
 * A licence that is over-allocated or unused is only visible on the licences
 * page; an administrator has to go looking. This sweep writes one system audit
 * event (and dispatches one webhook) per licence per kind, with a cooldown so a
 * steady-state tenant is not notified every day. The audit log is the dedupe
 * store, matching the credential-expiry sweep, so there is no alert table to
 * keep consistent.
 */

export const SOFTWARE_LICENCE_OVER_ALLOCATED_ACTION =
  SYSTEM_AUDIT_ACTIONS.softwareLicenceOverAllocated;

export const SOFTWARE_LICENCE_UNUSED_ACTION = SYSTEM_AUDIT_ACTIONS.softwareLicenceUnused;

const DAY_MS = 24 * 60 * 60 * 1000;

export const SOFTWARE_LICENCE_DEFAULT_UNUSED_DAYS = 90;
export const SOFTWARE_LICENCE_DEFAULT_COOLDOWN_DAYS = 7;

export type SoftwareComplianceAlertSweepOptions = {
  /** Injectable clock for tests. Defaults to new Date(). */
  readonly now?: Date;
  /** Days without reported use before a title is alerted as unused. */
  readonly licenceUnusedDays?: number;
  /** Do not repeat the same licence/kind alert inside this window. */
  readonly licenceAlertCooldownDays?: number;
  /** Application secret needed to sign webhook events. */
  readonly webhookAuthSecret?: string;
  /** Disable the sweep (for example in tests). Defaults to true. */
  readonly softwareComplianceAlerts?: boolean;
};

export type SoftwareComplianceAlertSweepResult = {
  /** Audit events written this run. */
  readonly softwareLicenceAlerts: number;
};

const AlertMetadata = Schema.Struct({
  licenceId: Schema.optional(Schema.String),
});

const utcDay = (value: Date): string => value.toISOString().slice(0, 10);

const clampDays = (value: number | undefined, fallback: number, max: number) => {
  if (value === undefined || !Number.isFinite(value)) return fallback;

  return Math.min(Math.max(Math.trunc(value), 1), max);
};

/** An unused title for the configured window, on a platform that reports use. */
export const isUnusedLicence = (
  licence: Pick<LicenceComplianceRow, "status" | "seatsOwned" | "lastUsedAt">,
  cutoffDay: string,
): boolean =>
  licence.status !== "unknown" &&
  licence.seatsOwned > 0 &&
  (licence.lastUsedAt === null || licence.lastUsedAt < cutoffDay);

const alertMetadata = (licence: LicenceComplianceRow) => ({
  licenceId: licence.id,
  name: licence.name,
  platform: licence.platform,
  identifier: licence.identifier,
  seatsOwned: licence.seatsOwned,
  installedDevices: licence.installedDevices,
  usedLast30Days: licence.usedLast30Days,
  usedLast90Days: licence.usedLast90Days,
  overBy: licence.overBy,
  lastUsedAt: licence.lastUsedAt,
  renewalAt: licence.renewalAt,
  status: licence.status,
});

const emitAlert = (input: {
  readonly db: Parameters<typeof dispatchWebhookEvent>[0];
  readonly organizationId: string;
  readonly licence: LicenceComplianceRow;
  readonly kind: "over-allocated" | "unused";
  readonly now: Date;
  readonly authSecret?: string;
}) =>
  Effect.gen(function* () {
    const action =
      input.kind === "over-allocated"
        ? SOFTWARE_LICENCE_OVER_ALLOCATED_ACTION
        : SOFTWARE_LICENCE_UNUSED_ACTION;
    const metadata = alertMetadata(input.licence);

    yield* input.db.insert(s.auditLog).values({
      id: systemAuditId(),
      ...systemAuditValues(
        {
          organizationId: input.organizationId,
          action,
          targetType: "licensed_software",
          targetId: input.licence.id,
          metadata,
        },
        { createdAt: input.now },
      ),
    });

    yield* dispatchWebhookEvent(
      input.db,
      {
        organizationId: input.organizationId,
        type:
          input.kind === "over-allocated"
            ? "software.licence_over_allocated"
            : "software.licence_unused",
        data: {
          targetType: "licensed_software",
          targetId: input.licence.id,
          ...metadata,
        },
      },
      { now: input.now, authSecret: input.authSecret } satisfies WebhookDeliveryOptions,
    ).pipe(
      Effect.catchCause((cause) =>
        Cause.hasInterrupts(cause)
          ? Effect.failCause(cause)
          : Effect.logError("Software licence alert webhook failed", {
              organizationId: input.organizationId,
              licenceId: input.licence.id,
              cause,
            }),
      ),
    );
  });

export const runSoftwareComplianceAlertSweep = (
  options: SoftwareComplianceAlertSweepOptions = {},
): Effect.Effect<SoftwareComplianceAlertSweepResult, unknown, Db | HttpClient.HttpClient> =>
  Effect.gen(function* () {
    const db = yield* Db;
    const now = options.now ?? new Date();
    const result = { softwareLicenceAlerts: 0 };

    if (options.softwareComplianceAlerts === false) return result;

    const unusedDays = clampDays(
      options.licenceUnusedDays,
      SOFTWARE_LICENCE_DEFAULT_UNUSED_DAYS,
      730,
    );
    const cooldownDays = clampDays(
      options.licenceAlertCooldownDays,
      SOFTWARE_LICENCE_DEFAULT_COOLDOWN_DAYS,
      90,
    );
    const cutoffDay = utcDay(new Date(now.getTime() - unusedDays * DAY_MS));
    const cooldownStart = new Date(now.getTime() - cooldownDays * DAY_MS);

    const organizations = yield* db
      .select({
        id: s.organization.id,
        name: s.organization.name,
        applicationUsageEnabled: s.organization.applicationUsageEnabled,
        applicationUsageRetentionDays: s.organization.applicationUsageRetentionDays,
      })
      .from(s.organization);

    for (const organization of organizations) {
      const report = yield* loadSoftwareComplianceReport(db, organization, now);

      const recent = yield* db
        .select({ action: s.auditLog.action, metadata: s.auditLog.metadata })
        .from(s.auditLog)
        .where(
          and(
            eq(s.auditLog.organizationId, organization.id),
            inArray(s.auditLog.action, [
              SOFTWARE_LICENCE_OVER_ALLOCATED_ACTION,
              SOFTWARE_LICENCE_UNUSED_ACTION,
            ]),
            gte(s.auditLog.createdAt, cooldownStart),
          ),
        );

      const alerted = new Set<string>();

      for (const entry of recent) {
        const metadata = Option.getOrUndefined(
          Schema.decodeUnknownOption(AlertMetadata)(entry.metadata),
        );

        if (metadata?.licenceId) alerted.add(entry.action + ":" + metadata.licenceId);
      }

      const overAllocated = report.licences.filter(
        (licence) => licence.status === "over-allocated" && licence.overBy > 0,
      );
      const overAllocatedIds = new Set(overAllocated.map((licence) => licence.id));
      // One alert per title: an over-allocated licence is already flagged even
      // when the same title is also unused. "Unused" is reserved for titles
      // that fit their seats but have no reported use.
      const unused = report.licences.filter(
        (licence) => !overAllocatedIds.has(licence.id) && isUnusedLicence(licence, cutoffDay),
      );

      for (const licence of overAllocated) {
        const key = SOFTWARE_LICENCE_OVER_ALLOCATED_ACTION + ":" + licence.id;

        if (alerted.has(key)) continue;

        yield* emitAlert({
          db,
          organizationId: organization.id,
          licence,
          kind: "over-allocated",
          now,
          authSecret: options.webhookAuthSecret,
        });
        result.softwareLicenceAlerts += 1;
      }

      for (const licence of unused) {
        const key = SOFTWARE_LICENCE_UNUSED_ACTION + ":" + licence.id;

        if (alerted.has(key)) continue;

        yield* emitAlert({
          db,
          organizationId: organization.id,
          licence,
          kind: "unused",
          now,
          authSecret: options.webhookAuthSecret,
        });
        result.softwareLicenceAlerts += 1;
      }
    }

    return result;
  });
