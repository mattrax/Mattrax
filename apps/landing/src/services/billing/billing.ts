import { Effect } from "effect";
import type Stripe from "stripe";
import type { ApiError } from "../base/api";
import { Forbidden } from "../base/api";
import { notFound, nowSeconds, servicesUnavailable } from "../platform/common";
import { LIVE_SUBSCRIPTION_STATUSES } from "../base/constants";
import { ServicesConfig } from "../platform/platform";
import type { Allowance, Usage } from "../tenancy/protocol";
import { isKeyId } from "../trust/signing";
import { StripeClient, stripePriceIds } from "../platform/stripe";
import { askAccess } from "../tenancy/tenants";
import type { Account } from "../trust/tokens";
import { isHosted } from "../platform/hosting";
import { parseTenantId } from "../base/tenant-ids";

export const METER_EVENT_NAME = "mattrax_cloud_active_devices";
export const BILLING_PERMISSION = "billing:manage";
export const UNREACHABLE_MESSAGE = "Mattrax Cloud Services couldn't reach your server, try again.";
export const TRIAL_DAYS = 30;
export const UNSUBSCRIBED_ALLOWANCE_SECONDS = 60 * 60;

export interface BillingSession {
  readonly kind: "checkout" | "portal";
  readonly url: string;
}

const stripeFailed = (error: unknown) =>
  Effect.logWarning("A Stripe call failed", error).pipe(Effect.andThen(Effect.fail(servicesUnavailable("Stripe is having an issue, try again."))));

const stripe = <A>(run: (client: Stripe) => Promise<A>) => StripeClient.call(run).pipe(Effect.catch(stripeFailed));

const customerId = (customer: string | { readonly id: string }) => (typeof customer === "string" ? customer : customer.id);

export const customerQuery = (keyId: string, tenantId: string) => `metadata['server_key']:'${keyId}' AND metadata['tenant_id']:'${tenantId}'`;

type SubscriptionLike = {
  readonly customer: string | { readonly id: string };
  readonly items: { readonly data: readonly { readonly current_period_end: number }[] };
};

interface BillingCustomerLike {
  readonly id: string;
}

interface BillingSubscriptionLike {
  readonly status: string;
}

interface BillingData {
  readonly customers: readonly BillingCustomerLike[];
  readonly subscriptions: readonly BillingSubscriptionLike[];
  readonly live: readonly SubscriptionLike[];
}

export type BillingAction =
  | { readonly kind: "portal"; readonly customer: string }
  | { readonly kind: "checkout"; readonly existingCustomer: string | null; readonly trial: boolean };

export const planBilling = (billing: BillingData): BillingAction => {
  const live = billing.live[0];
  if (live) return { kind: "portal", customer: customerId(live.customer) };
  return { kind: "checkout", existingCustomer: billing.customers[0]?.id ?? null, trial: billing.subscriptions.length === 0 };
};

export type BillingAccess =
  | { readonly kind: "ok"; readonly tenant: { readonly tenant_id: string; readonly name: string; readonly permissions: readonly string[] } }
  | { readonly kind: "unreachable" }
  | { readonly kind: "forbidden" };

export const billingAccess = (answer: { readonly tenants: readonly { readonly tenant_id: string; readonly name: string; readonly permissions: readonly string[] }[] } | null, tenantId: string): BillingAccess => {
  if (answer === null) return { kind: "unreachable" };
  const tenant = answer.tenants.find((entry) => entry.tenant_id === tenantId);
  if (!tenant?.permissions.includes(BILLING_PERMISSION)) return { kind: "forbidden" };
  return { kind: "ok", tenant };
};

const tenantBilling = (keyId: string, tenantId: string) =>
  Effect.gen(function* () {
    const customers = (yield* stripe((client) => client.customers.search({ query: customerQuery(keyId, tenantId), limit: 100 }))).data;
    const lists = yield* Effect.forEach(customers, (customer) => stripe((client) => client.subscriptions.list({ customer: customer.id, status: "all", limit: 100 })));
    const subscriptions = lists.flatMap((list) => list.data);
    return { customers, subscriptions, live: subscriptions.filter((subscription) => LIVE_SUBSCRIPTION_STATUSES.includes(subscription.status)) };
  });

export const billingPermitted = (account: Account, keyId: string, tenantId: string) =>
  Effect.gen(function* () {
    const answer = yield* askAccess(keyId, account).pipe(
      Effect.catchTag("ServerRequestFailed", (error) => Effect.logInfo("A server did not answer access for billing", { keyId, error: error.error }).pipe(Effect.as(null))),
    );
    const access = billingAccess(answer, tenantId);
    if (access.kind === "unreachable") return yield* servicesUnavailable(UNREACHABLE_MESSAGE);
    if (access.kind === "forbidden") {
      return yield* new Forbidden({ code: "not_allowed", message: "You need the billing:manage permission on this tenant to manage its billing." });
    }
    return access.tenant;
  });

export const startBilling = (account: Account, server: string, tenant: string) =>
  Effect.gen(function* () {
    const tenantId = parseTenantId(tenant);
    if (!isKeyId(server) || !tenantId) return yield* notFound();
    if (!(yield* isHosted(server))) {
      return yield* new Forbidden({ code: "not_billed", message: "Only tenants hosted on Mattrax Cloud are billed." });
    }
    yield* billingPermitted(account, server, tenantId);
    const billing = yield* tenantBilling(server, tenantId);
    const config = yield* ServicesConfig;
    const returnUrl = `${config.publicUrl}/services/t/${encodeURIComponent(server)}/${encodeURIComponent(tenantId)}`;
    const action = planBilling(billing);
    if (action.kind === "portal") {
      const portal = yield* stripe((client) => client.billingPortal.sessions.create({ customer: action.customer, return_url: returnUrl }));
      return { kind: "portal", url: portal.url } satisfies BillingSession;
    }
    const metadata = { server_key: server, tenant_id: tenantId };
    const customer =
      action.existingCustomer ??
      (yield* stripe((client) => client.customers.create({ metadata }, { idempotencyKey: `customer:${server}:${tenantId}` }))).id;
    const prices = yield* stripe((client) => stripePriceIds(client));
    const session = yield* stripe((client) =>
      client.checkout.sessions.create({
        mode: "subscription",
        customer,
        line_items: [{ price: prices.cloudDevice }],
        billing_address_collection: "required",
        allow_promotion_codes: true,
        customer_update: { address: "auto", name: "auto" },
        metadata,
        subscription_data: { metadata, ...(action.trial ? { trial_period_days: TRIAL_DAYS } : null) },
        success_url: returnUrl,
        cancel_url: returnUrl,
      }),
    );
    if (!session.url) return yield* servicesUnavailable("Stripe did not return a Checkout link, try again.");
    return { kind: "checkout", url: session.url } satisfies BillingSession;
  }) satisfies Effect.Effect<BillingSession, ApiError, unknown>;

export const endTenantBilling = (keyId: string, tenantId: string) =>
  Effect.gen(function* () {
    for (const subscription of (yield* tenantBilling(keyId, tenantId)).live) {
      yield* stripe((client) => client.subscriptions.cancel(subscription.id));
      yield* Effect.logInfo("Cancelled a purged tenant's Stripe subscription", { keyId, tenantId, subscription: subscription.id });
    }
  });

const periodEnd = (subscription: SubscriptionLike) => {
  const ends = subscription.items.data.map((item) => item.current_period_end);
  return ends.length === 0 ? null : Math.min(...ends);
};

export interface UsageDecision {
  readonly allowance: Allowance;
  readonly meter: { readonly customer: string; readonly value: number } | null;
}

export const decideUsage = (options: {
  readonly hosted: boolean;
  readonly activeDevices: number;
  readonly freeDevices: number;
  readonly now: number;
  readonly live: SubscriptionLike | null;
}): UsageDecision | null => {
  const { hosted, activeDevices, freeDevices, now, live } = options;
  if (!hosted) return null;
  if (!live) {
    return {
      allowance: { allowed_devices: freeDevices, free_devices: freeDevices, valid_until: now + UNSUBSCRIBED_ALLOWANCE_SECONDS },
      meter: null,
    };
  }
  return {
    allowance: {
      allowed_devices: null,
      free_devices: freeDevices,
      valid_until: periodEnd(live) ?? now + UNSUBSCRIBED_ALLOWANCE_SECONDS,
    },
    meter: { customer: customerId(live.customer), value: Math.max(0, activeDevices - freeDevices) },
  };
};

export const tenantUsage = (keyId: string, usage: Usage) =>
  Effect.gen(function* () {
    const hosted = yield* isHosted(keyId);
    if (!hosted) return null satisfies Allowance;
    const config = yield* ServicesConfig;
    const now = yield* nowSeconds;
    const live = (yield* tenantBilling(keyId, usage.tenant_id)).live[0] ?? null;
    const decision = decideUsage({
      hosted,
      activeDevices: usage.active_devices,
      freeDevices: config.freeDevices,
      now,
      live,
    });
    if (decision === null) return null satisfies Allowance;
    const meter = decision.meter;
    if (meter) {
      yield* stripe((client) =>
        client.billing.meterEvents.create({
          event_name: METER_EVENT_NAME,
          payload: { stripe_customer_id: meter.customer, value: String(meter.value) },
        }),
      );
    }
    return decision.allowance;
  });
