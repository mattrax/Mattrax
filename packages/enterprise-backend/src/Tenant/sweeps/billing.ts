import { count, eq } from "drizzle-orm";
import { Effect, Exit } from "effect";
import { Db, billableDeviceCount, schema as s } from "@mattrax/enterprise-core";

export type BillingUsageSweepOptions = {
  /** Injectable clock for tests. Defaults to `new Date()`. */
  readonly now?: Date;
  /**
   * Billing client used to report per-tenant usage. The services deployment
   * reconciles Stripe seats from these snapshots; omit it to skip the sweep.
   */
  readonly billing?: {
    readonly reportUsage: (input: {
      readonly organizationId: string;
      readonly deviceCount: number;
      readonly devicesUsed: number;
      readonly tenantCount: number;
    }) => Effect.Effect<void, unknown>;
  };
};

export type BillingUsageSweepResult = {
  /** Tenant usage snapshots accepted by the billing service. */
  readonly billingUsageReported: number;
  /** Tenant usage snapshots the billing service rejected; retried next run. */
  readonly billingUsageFailed: number;
};

/**
 * Billing usage. Devices live in this database but billing lives in the
 * services deployment, so report a snapshot per tenant. The services
 * deployment reconciles paid seats from it and retries a lost report in its own
 * nightly sweep. A rejected report is counted, not thrown, so one tenant cannot
 * block the rest.
 */
export const runBillingUsageSweep = (
  options: BillingUsageSweepOptions = {},
): Effect.Effect<BillingUsageSweepResult, unknown, Db> =>
  Effect.gen(function* () {
    const db = yield* Db;
    const result = {
      billingUsageReported: 0,
      billingUsageFailed: 0,
    };

    if (!options.billing) return result;

    const organizations = yield* db
      .select({ id: s.organization.id })
      .from(s.organization)
      .orderBy(s.organization.createdAt)
      .limit(1_000);

    for (const organization of organizations) {
      const [devices] = yield* db
        .select({ value: count() })
        .from(s.device)
        .where(eq(s.device.organizationId, organization.id));

      const billable = yield* billableDeviceCount(db, organization.id);

      const reported = yield* options.billing
        .reportUsage({
          organizationId: organization.id,
          deviceCount: billable,
          devicesUsed: devices?.value ?? 0,
          tenantCount: 0,
        })
        .pipe(Effect.exit);

      if (Exit.isSuccess(reported)) result.billingUsageReported += 1;
      else result.billingUsageFailed += 1;
    }

    return result;
  });
