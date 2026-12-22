import { Effect } from "effect";
import { DAY, nowSeconds } from "./common";
import { LinkStore } from "./link-store";
import type { TenantLink, LinkStatus } from "./link-store";
import { ServicesConfig } from "./platform";
import { StripeClient } from "./stripe";
import type { AppServices } from "./runtime";

export const PLAN_CLOUD = "services";
export const PLAN_SELF_HOSTED = "services-self-hosted";
export const METER_EVENT_NAME = "mattrax_cloud_active_devices";
export const FREE_DEVICES_PER_SERVER = 5;
export const LIVE_SUBSCRIPTION_STATUSES = ["active", "trialing", "past_due"];
export const BILLABLE_HEARTBEAT_WINDOW = 35 * DAY;

export const stripePlans = (prices: { readonly cloudDevice: string; readonly selfHosted: string }) => [
  { name: PLAN_CLOUD, priceId: prices.cloudDevice, freeTrial: { days: 30 } },
  {
    name: PLAN_SELF_HOSTED,
    priceId: prices.cloudDevice,
    lineItems: [{ price: prices.selfHosted, quantity: 1 }],
    freeTrial: { days: 30 },
  },
];

export const billingUrlFor = (organizationId: string) =>
  Effect.gen(function* () {
    const config = yield* ServicesConfig;
    return `${config.publicUrl}/services/o/${organizationId}/billing`;
  });

export const hasLiveSubscription = (organizationId: string) =>
  Effect.gen(function* () {
    const links = yield* LinkStore;
    const subscriptions = yield* links.subscriptionsFor(organizationId);
    return subscriptions.some((subscription) => LIVE_SUBSCRIPTION_STATUSES.includes(subscription.status));
  });

export const authorizeReference = (userId: string, organizationId: string) =>
  Effect.gen(function* () {
    const links = yield* LinkStore;
    const role = yield* links.membership(organizationId, userId);
    return role === "owner" || role === "admin";
  }) satisfies Effect.Effect<boolean, never, AppServices>;

/**
 * Make the organisation's licensed self-hosted item match its active
 * self-hosted links. Adds it, changes its quantity, or removes it at zero.
 * Callers treat failure as non-fatal: the daily cron repairs what is missed.
 */
export const syncSelfHostedItem = (organizationId: string) =>
  Effect.gen(function* () {
    const config = yield* ServicesConfig;
    const links = yield* LinkStore;
    const subscriptions = (yield* links.subscriptionsFor(organizationId)).filter(
      (subscription) => LIVE_SUBSCRIPTION_STATUSES.includes(subscription.status) && subscription.stripe_subscription_id,
    );
    const subscription = subscriptions[0];
    if (!subscription?.stripe_subscription_id) return;
    const quantity = (yield* links.linksForOrganization(organizationId)).filter(
      (link) => !link.hosted && link.status === "active",
    ).length;
    const stripeSubscriptionId = subscription.stripe_subscription_id;
    const current = yield* StripeClient.call((stripe) => stripe.subscriptions.retrieve(stripeSubscriptionId));
    const item = current.items.data.find((line) => line.price.id === config.stripePriceSelfHosted);
    if (item && quantity === 0) {
      yield* StripeClient.call((stripe) => stripe.subscriptionItems.del(item.id));
    } else if (item && item.quantity !== quantity) {
      yield* StripeClient.call((stripe) => stripe.subscriptionItems.update(item.id, { quantity }));
    } else if (!item && quantity > 0) {
      yield* StripeClient.call((stripe) =>
        stripe.subscriptionItems.create({ subscription: stripeSubscriptionId, price: config.stripePriceSelfHosted, quantity }),
      );
    }
  }) satisfies Effect.Effect<void, unknown, AppServices>;

export const onSubscriptionComplete = (organizationId: string) =>
  syncSelfHostedItem(organizationId).pipe(
    Effect.catch((cause) => Effect.logWarning("Could not sync the self-hosted subscription item", cause)),
  ) satisfies Effect.Effect<void, never, AppServices>;

/** The one writer of `tenant_links.status`. Stripe sync is best-effort. */
export const setLinkStatus = (link: TenantLink, status: LinkStatus) =>
  Effect.gen(function* () {
    const links = yield* LinkStore;
    yield* links.setStatus(link.id, status);
    yield* onSubscriptionComplete(link.organizationId);
  }) satisfies Effect.Effect<void, never, AppServices>;

export const linkBilling = (link: TenantLink) =>
  Effect.gen(function* () {
    const links = yield* LinkStore;
    const now = yield* nowSeconds;
    const live = yield* hasLiveSubscription(link.organizationId);
    const billingUrl = yield* billingUrlFor(link.organizationId);
    if (link.hosted) {
      const billable = yield* links.billableDevicesForOrganization(link.organizationId, now - BILLABLE_HEARTBEAT_WINDOW);
      if (billable === 0) return { billing_status: "free" as const };
      if (live) return { billing_status: "active" as const };
      return { billing_status: "none" as const, billing_url: billingUrl };
    }
    if (live) return { billing_status: "active" as const };
    return { billing_status: "lapsed" as const, billing_url: billingUrl };
  }) satisfies Effect.Effect<BillingResult, unknown, AppServices>;

export interface BillingResult {
  readonly billing_status: "free" | "active" | "none" | "lapsed";
  readonly billing_url?: string;
}

