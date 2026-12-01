import { Effect } from "effect";
import { count, eq } from "drizzle-orm";
import type { EnterpriseDb } from "./db.ts";
import { device, organization } from "./schema.ts";
import { DEFAULT_PLAN_NAME, planLimitsFor } from "./planLimitsConfig.ts";
import type { PlanLimit, PlanLimitsConfig } from "./planLimitsConfig.ts";

export {
  DEFAULT_PLAN_NAME,
  parsePlanLimits,
  planLimitsFor,
  UNLIMITED_PLAN_LIMITS,
} from "./planLimitsConfig.ts";
export type { PlanLimit, PlanLimits, PlanLimitsConfig } from "./planLimitsConfig.ts";

/** Subscription states that no longer grant their stored plan. */
const DOWNGRADED_SUBSCRIPTION_STATUSES = new Set(["canceled", "incomplete_expired", "unpaid"]);

const planNameForSubscription = (
  subscription:
    | { readonly plan?: string | null; readonly status?: string | null }
    | null
    | undefined,
  config: PlanLimitsConfig | undefined,
) => {
  const fallback = config?.defaultPlan ?? DEFAULT_PLAN_NAME;

  if (!subscription) return fallback;
  const status = subscription.status?.trim().toLowerCase();

  if (status && DOWNGRADED_SUBSCRIPTION_STATUSES.has(status)) return fallback;

  return subscription.plan?.trim() || fallback;
};

export type PlanResolutionInput = {
  readonly db: EnterpriseDb;
  readonly organizationId: string;
  readonly config?: PlanLimitsConfig;
};

/**
 * Effective plan for a tenant. The organisation row carries the entitlement
 * cached from the services billing deployment; a tenant without one (or with
 * a lapsed subscription) uses the configured default plan.
 */
export const planForOrganization = (input: PlanResolutionInput) =>
  Effect.gen(function* () {
    const [row] = yield* input.db
      .select({ plan: organization.billingPlan, status: organization.billingStatus })
      .from(organization)
      .where(eq(organization.id, input.organizationId))
      .limit(1);

    return planNameForSubscription(row, input.config);
  });

/** Exact number of device rows (any status) for a tenant. */
export const countOrganizationDevices = (db: EnterpriseDb, organizationId: string) =>
  Effect.gen(function* () {
    const [row] = yield* db
      .select({ value: count() })
      .from(device)
      .where(eq(device.organizationId, organizationId));

    return row?.value ?? 0;
  });

export type DeviceLimitStatus = {
  readonly plan: string;
  /** `null` when the plan is unlimited. */
  readonly limit: PlanLimit;
  /**
   * Devices currently counted against the limit, capped at `limit + 1` so an
   * over-limit tenant does not require loading every row. `null` when the plan
   * is unlimited (usage is not counted).
   */
  readonly used: number | null;
  /** True when another device cannot be added (`used >= limit`). */
  readonly reached: boolean;
  /** True when usage is already above the limit (`used > limit`). */
  readonly overLimit: boolean;
};

/**
 * Resolve a tenant's device limit and current usage. Existing devices are
 * never deleted: an organisation already above a newly lowered limit keeps all
 * of its rows and is simply blocked from adding more.
 */
export const deviceLimitForOrganization = (input: PlanResolutionInput) =>
  Effect.gen(function* () {
    const plan = yield* planForOrganization(input);
    const limit = planLimitsFor(input.config, plan).devices;

    if (limit === null) return { plan, limit, used: null, reached: false, overLimit: false };

    const rows = yield* input.db
      .select({ id: device.id })
      .from(device)
      .where(eq(device.organizationId, input.organizationId))
      .limit(limit + 1);

    const used = rows.length;

    return { plan, limit, used, reached: used >= limit, overLimit: used > limit };
  });

const hasOwnerRole = (role: string | null | undefined) =>
  (role ?? "")
    .split(",")
    .map((part) => part.trim())
    .includes("owner");

/** Organisations where the account is an owner. */
export const ownedTenantIds = (db: EnterpriseDb, accountId: string) =>
  Effect.gen(function* () {
    const memberships = yield* db.query.member.findMany({ where: { accountId } });

    return [
      ...new Set(
        memberships
          .filter((row) => row.customRoleId == null && hasOwnerRole(row.role))
          .map((row) => row.organizationId),
      ),
    ];
  });

const morePermissive = (candidate: PlanLimit, current: PlanLimit) =>
  (candidate ?? Number.POSITIVE_INFINITY) > (current ?? Number.POSITIVE_INFINITY);

export type TenantLimitStatus = {
  readonly plan: string;
  readonly limit: PlanLimit;
  readonly used: number;
  /** True when another tenant cannot be created (`used >= limit`). */
  readonly reached: boolean;
  /** True when usage is already above the limit (`used > limit`). */
  readonly overLimit: boolean;
};

/**
 * Tenant-creation limit for an account, based on the most permissive plan
 * among the tenants it already owns. New accounts use the default plan.
 */
export const tenantLimitForAccount = (input: {
  readonly db: EnterpriseDb;
  readonly accountId: string;
  readonly config?: PlanLimitsConfig;
}) =>
  Effect.gen(function* () {
    const owned = yield* ownedTenantIds(input.db, input.accountId);
    const used = owned.length;

    if (!input.config?.configured) {
      return {
        plan: input.config?.defaultPlan ?? DEFAULT_PLAN_NAME,
        limit: null,
        used,
        reached: false,
        overLimit: false,
      };
    }

    let plan = input.config.defaultPlan;
    let best = planLimitsFor(input.config, plan);

    for (const organizationId of owned) {
      const [row] = yield* input.db
        .select({ plan: organization.billingPlan, status: organization.billingStatus })
        .from(organization)
        .where(eq(organization.id, organizationId))
        .limit(1);

      const candidatePlan = planNameForSubscription(row, input.config);
      const candidate = planLimitsFor(input.config, candidatePlan);

      if (morePermissive(candidate.tenants, best.tenants)) {
        best = candidate;
        plan = candidatePlan;
      }
    }

    const limit = best.tenants;

    return {
      plan,
      limit,
      used,
      reached: limit !== null && used >= limit,
      overLimit: limit !== null && used > limit,
    };
  });
