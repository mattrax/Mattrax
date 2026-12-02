import { Effect } from "effect";
import { and, asc, countDistinct, desc, eq, gte, max, sum } from "drizzle-orm";
import { schema as s } from "@mattrax/enterprise-core";
import {
  APPLICATION_USAGE_DEFAULT_RETENTION_DAYS,
  APPLICATION_USAGE_MAX_RETENTION_DAYS,
  APPLICATION_USAGE_MIN_RETENTION_DAYS,
  SOFTWARE_COMPLIANCE_MAX_APPLICATIONS,
  appleApplicationFamily,
  buildSoftwareComplianceReport,
  licensedSoftwareNodeFromRow,
} from "@mattrax/enterprise-domain";
import type { SoftwareComplianceReport } from "@mattrax/enterprise-domain";
import type { EnterpriseDb } from "../schema.ts";

/**
 * The tenant-wide usage and licence compliance report, as one reusable read.
 *
 * The dashboard usage dataset, the maintenance alerts and (through the API
 * handler) the licences page must agree on what "unused" and "over-allocated"
 * mean. That definition lives in the domain builder; this loader is the single
 * database read that feeds it.
 */

const queryEffect = <A, E, R>(builder: Effect.Effect<A, E, R>): Effect.Effect<A, E, R> =>
  Effect.gen(function* () {
    return yield* builder;
  });

const platform = (value: string): "apple" | "win" | "android" =>
  value === "win" ? "win" : value === "android" ? "android" : "apple";

const day = (at: Date, daysAgo: number): string =>
  new Date(at.getTime() - daysAgo * 24 * 60 * 60 * 1_000).toISOString().slice(0, 10);

export type SoftwareComplianceOrganization = {
  readonly id: string;
  readonly applicationUsageEnabled?: boolean | null;
  readonly applicationUsageRetentionDays?: number | null;
};

export const loadSoftwareComplianceReport = (
  db: EnterpriseDb,
  organization: SoftwareComplianceOrganization,
  at: Date,
): Effect.Effect<SoftwareComplianceReport, unknown> =>
  Effect.gen(function* () {
    const usageEnabled = organization.applicationUsageEnabled !== false;
    const retentionDays = Math.min(
      Math.max(
        organization.applicationUsageRetentionDays ?? APPLICATION_USAGE_DEFAULT_RETENTION_DAYS,
        APPLICATION_USAGE_MIN_RETENTION_DAYS,
      ),
      APPLICATION_USAGE_MAX_RETENTION_DAYS,
    );

    // "Last 30 days" includes today: now-29 through now.
    const cutoff30 = day(at, 29);
    const cutoff90 = day(at, 89);

    const [installed, usage30, usage90, usageTotals, licences] = yield* Effect.all(
      [
        queryEffect(
          db
            .select({
              applicationId: s.deviceApplication.bundleId,
              name: max(s.deviceApplication.name),
              platform: s.device.proto,
              osEdition: s.device.osEdition,
              deviceCount: countDistinct(s.deviceApplication.deviceId),
              lastReportedAt: max(s.deviceApplication.lastReportedAt),
            })
            .from(s.deviceApplication)
            .innerJoin(s.device, eq(s.device.id, s.deviceApplication.deviceId))
            .where(
              and(
                eq(s.deviceApplication.organizationId, organization.id),
                eq(s.device.status, "enrolled"),
              ),
            )
            .groupBy(s.deviceApplication.bundleId, s.device.proto, s.device.osEdition)
            .limit(SOFTWARE_COMPLIANCE_MAX_APPLICATIONS + 1),
        ),
        queryEffect(
          db
            .select({
              applicationId: s.applicationUsageDaily.bundleId,
              name: max(s.applicationUsageDaily.name),
              platform: s.applicationUsageDaily.platform,
              deviceCount: countDistinct(s.applicationUsageDaily.deviceId),
              lastDay: max(s.applicationUsageDaily.day),
              activeSeconds: sum(s.applicationUsageDaily.activeSeconds),
            })
            .from(s.applicationUsageDaily)
            .innerJoin(s.device, eq(s.device.id, s.applicationUsageDaily.deviceId))
            .where(
              and(
                eq(s.applicationUsageDaily.organizationId, organization.id),
                eq(s.device.status, "enrolled"),
                gte(s.applicationUsageDaily.day, cutoff30),
              ),
            )
            .groupBy(s.applicationUsageDaily.bundleId, s.applicationUsageDaily.platform),
        ),
        queryEffect(
          db
            .select({
              applicationId: s.applicationUsageDaily.bundleId,
              name: max(s.applicationUsageDaily.name),
              platform: s.applicationUsageDaily.platform,
              deviceCount: countDistinct(s.applicationUsageDaily.deviceId),
              lastDay: max(s.applicationUsageDaily.day),
              activeSeconds: sum(s.applicationUsageDaily.activeSeconds),
            })
            .from(s.applicationUsageDaily)
            .innerJoin(s.device, eq(s.device.id, s.applicationUsageDaily.deviceId))
            .where(
              and(
                eq(s.applicationUsageDaily.organizationId, organization.id),
                eq(s.device.status, "enrolled"),
                gte(s.applicationUsageDaily.day, cutoff90),
              ),
            )
            .groupBy(s.applicationUsageDaily.bundleId, s.applicationUsageDaily.platform),
        ),
        Effect.all(
          [
            queryEffect(
              db
                .select({ deviceId: s.applicationUsageDaily.deviceId })
                .from(s.applicationUsageDaily)
                .innerJoin(s.device, eq(s.device.id, s.applicationUsageDaily.deviceId))
                .where(
                  and(
                    eq(s.applicationUsageDaily.organizationId, organization.id),
                    eq(s.device.status, "enrolled"),
                    gte(s.applicationUsageDaily.day, cutoff90),
                  ),
                )
                .groupBy(s.applicationUsageDaily.deviceId),
            ),
            queryEffect(
              db
                .select({ lastDay: s.applicationUsageDaily.day })
                .from(s.applicationUsageDaily)
                .where(eq(s.applicationUsageDaily.organizationId, organization.id))
                .orderBy(desc(s.applicationUsageDaily.day))
                .limit(1),
            ),
          ],
          { concurrency: "unbounded" },
        ),
        queryEffect(
          db
            .select()
            .from(s.licensedSoftware)
            .where(eq(s.licensedSoftware.organizationId, organization.id))
            .orderBy(asc(s.licensedSoftware.name)),
        ),
      ],
      { concurrency: "unbounded" },
    );

    return buildSoftwareComplianceReport({
      now: at,
      usageEnabled,
      retentionDays,
      devicesReportingUsage: usageTotals[0]?.length ?? 0,
      lastReportedDay: usageTotals[1]?.[0]?.lastDay ?? null,
      installedTruncated: installed.length > SOFTWARE_COMPLIANCE_MAX_APPLICATIONS,
      installed: installed.slice(0, SOFTWARE_COMPLIANCE_MAX_APPLICATIONS).map((row) => ({
        applicationId: row.applicationId,
        name: row.name,
        platform: platform(row.platform),
        appleFamily: row.platform === "apple" ? appleApplicationFamily(row.osEdition) : null,
        deviceCount: Number(row.deviceCount) || 0,
        lastReportedAt: row.lastReportedAt ? new Date(row.lastReportedAt) : null,
      })),
      usage30: usage30.map((row) => ({
        applicationId: row.applicationId,
        name: row.name,
        platform: platform(row.platform),
        deviceCount: Number(row.deviceCount) || 0,
        lastDay: row.lastDay,
        activeSeconds: Number(row.activeSeconds) || 0,
      })),
      usage90: usage90.map((row) => ({
        applicationId: row.applicationId,
        name: row.name,
        platform: platform(row.platform),
        deviceCount: Number(row.deviceCount) || 0,
        lastDay: row.lastDay,
        activeSeconds: Number(row.activeSeconds) || 0,
      })),
      licences: licences.map((row) => ({
        ...licensedSoftwareNodeFromRow(row),
        createdAtDate: row.createdAt,
        updatedAtDate: row.updatedAt,
      })),
    });
  });

/**
 * Fetch only the tenant usage settings the report needs. The dashboard and the
 * alert sweep have an organisation id but not the full row.
 */
export const loadSoftwareComplianceOrganization = (
  db: EnterpriseDb,
  organizationId: string,
): Effect.Effect<SoftwareComplianceOrganization, unknown> =>
  Effect.gen(function* () {
    const [row] = yield* queryEffect(
      db
        .select({
          id: s.organization.id,
          applicationUsageEnabled: s.organization.applicationUsageEnabled,
          applicationUsageRetentionDays: s.organization.applicationUsageRetentionDays,
        })
        .from(s.organization)
        .where(eq(s.organization.id, organizationId))
        .limit(1),
    );

    return (
      row ?? {
        id: organizationId,
        applicationUsageEnabled: true,
        applicationUsageRetentionDays: APPLICATION_USAGE_DEFAULT_RETENTION_DAYS,
      }
    );
  });

