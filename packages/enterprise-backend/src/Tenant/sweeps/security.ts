import { eq } from "drizzle-orm";
import { Effect } from "effect";
import { Db } from "@mattrax/enterprise-core";
import { pruneSecurityEventsForOrganization } from "@mattrax/enterprise-core";
import { SECURITY_DEFAULT_RETENTION_DAYS } from "@mattrax/enterprise-domain";
import { schema as s } from "../../schema.ts";

export type SecurityRetentionSweepOptions = {
  /** Injectable clock for tests. Defaults to `new Date()`. */
  readonly now?: Date;
};

export type SecurityRetentionSweepResult = {
  readonly purgedSecurityEvents: number;
};

/**
 * Delete endpoint-security detections older than each tenant's retention
 * window. Rows are tenant-scoped and a missing settings row uses the default,
 * so a tenant that never opened the security page still gets bounded history.
 */
export const runSecurityRetentionSweep = (
  options: SecurityRetentionSweepOptions = {},
): Effect.Effect<SecurityRetentionSweepResult, unknown, Db> =>
  Effect.gen(function* () {
    const db = yield* Db;
    const now = options.now ?? new Date();
    const organizations = yield* db
      .selectDistinct({ organizationId: s.securityEvent.organizationId })
      .from(s.securityEvent);
    let purgedSecurityEvents = 0;

    for (const organization of organizations) {
      const [settings] = yield* db
        .select({ retentionDays: s.securitySettings.retentionDays })
        .from(s.securitySettings)
        .where(eq(s.securitySettings.organizationId, organization.organizationId))
        .limit(1);

      purgedSecurityEvents += yield* pruneSecurityEventsForOrganization({
        db,
        organizationId: organization.organizationId,
        retentionDays: settings?.retentionDays ?? SECURITY_DEFAULT_RETENTION_DAYS,
        now,
      });
    }

    return { purgedSecurityEvents };
  });
