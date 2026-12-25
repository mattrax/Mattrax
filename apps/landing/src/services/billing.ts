import { Effect } from "effect";
import type Stripe from "stripe";
import type { ApiError } from "./api";
import { Forbidden } from "./api";
import { notFound, nowSeconds, servicesUnavailable } from "./common";
import { LIVE_SUBSCRIPTION_STATUSES } from "./constants";
import { ServicesConfig } from "./platform";
import type { Allowance, Usage } from "./protocol";
import { isKeyId } from "./signing";
import { StripeClient, stripePriceIds } from "./stripe";
import { askAccess } from "./tenants";
import type { Account } from "./tokens";
import { parseTenantId } from "./tokens";

export const METER_EVENT_NAME = "mattrax_cloud_active_devices";
export const BILLING_PERMISSION = "billing:manage";
export const UNREACHABLE_MESSAGE = "Mattrax Cloud Services couldn't reach your server, try again.";
export const TRIAL_DAYS = 30;
export const UNSUBSCRIBED_ALLOWANCE_SECONDS = 60 * 60;

export interface BillingSession {
  readonly kind: "checkout" | "portal";
  readonly url: string;
}

export const isHosted = (keyId: string) => Effect.map(ServicesConfig, (config) => config.hostedServerKeys.includes(keyId));

const stripeFailed = (error: unknown) =>
  Effect.logWarning("A Stripe call failed", error).pipe(Effect.andThen(Effect.fail(servicesUnavailable("Stripe is having an issue, try again."))));

const stripe = <A>(run: (client: Stripe) => Promise<A>) => StripeClient.call(run).pipe(Effect.catch(stripeFailed));

const customerId = (customer: string | { readonly id: string }) => (typeof customer === "string" ? customer : customer.id);

export const customerQuery = (keyId: string, tenantId: string) => `metadata['server_key']:'${keyId}' AND metadata['tenant_id']:'${tenantId}'`;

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
    if (answer === null) return yield* servicesUnavailable(UNREACHABLE_MESSAGE);
    const tenant = answer.tenants.find((entry) => entry.tenant_id === tenantId);
    if (!tenant?.permissions.includes(BILLING_PERMISSION)) {
      return yield* new Forbidden({ code: "not_allowed", message: "You need the billing:manage permission on this tenant to manage its billing." });
    }
    return tenant;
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
    const live = billing.live[0];
    if (live) {
      const portal = yield* stripe((client) => client.billingPortal.sessions.create({ customer: customerId(live.customer), return_url: returnUrl }));
      return { kind: "portal", url: portal.url } satisfies BillingSession;
    }
    const metadata = { server_key: server, tenant_id: tenantId };
    const customer =
      billing.customers[0]?.id ??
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
        subscription_data: { metadata, ...(billing.subscriptions.length === 0 ? { trial_period_days: TRIAL_DAYS } : null) },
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

const periodEnd = (subscription: Stripe.Subscription) => {
  const ends = subscription.items.data.map((item) => item.current_period_end);
  return ends.length === 0 ? null : Math.min(...ends);
};

export const tenantUsage = (keyId: string, usage: Usage) =>
  Effect.gen(function* () {
    if (!(yield* isHosted(keyId))) return null satisfies Allowance;
    const config = yield* ServicesConfig;
    const now = yield* nowSeconds;
    const live = (yield* tenantBilling(keyId, usage.tenant_id)).live[0];
    const unsubscribed = { allowed_devices: config.freeDevices, free_devices: config.freeDevices, valid_until: now + UNSUBSCRIBED_ALLOWANCE_SECONDS };
    if (!live) return unsubscribed satisfies Allowance;
    const value = Math.max(0, usage.active_devices - config.freeDevices);
    yield* stripe((client) =>
      client.billing.meterEvents.create({ event_name: METER_EVENT_NAME, payload: { stripe_customer_id: customerId(live.customer), value: String(value) } }),
    );
    return { allowed_devices: null, free_devices: config.freeDevices, valid_until: periodEnd(live) ?? now + UNSUBSCRIBED_ALLOWANCE_SECONDS } satisfies Allowance;
  });
