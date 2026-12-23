import { Effect } from "effect";
import type Stripe from "stripe";
import { DAY, nowSeconds } from "./common";
import { LinkStore } from "./link-store";
import type { TenantLink, LinkStatus } from "./link-store";
import { ServicesConfig } from "./platform";
import { PRICE_LOOKUP_KEYS, StripeClient, isSelfHostedItem } from "./stripe";
import type { StripePriceIds } from "./stripe";
import type { AppServices } from "./runtime";

export const PLAN_CLOUD = "services";
export const PLAN_SELF_HOSTED = "services-self-hosted";
export const METER_EVENT_NAME = "mattrax_cloud_active_devices";
export { FREE_DEVICES_PER_SERVER } from "./constants";
export const LIVE_SUBSCRIPTION_STATUSES = ["active", "trialing", "past_due"];
export const BILLABLE_HEARTBEAT_WINDOW = 35 * DAY;

export const stripePlans = (prices: StripePriceIds) => [
  { name: PLAN_CLOUD, priceId: prices.cloudDevice, lookupKey: PRICE_LOOKUP_KEYS.cloudDevice, freeTrial: { days: 30 } },
  {
    name: PLAN_SELF_HOSTED,
    priceId: prices.cloudDevice,
    lookupKey: PRICE_LOOKUP_KEYS.cloudDevice,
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

/**
 * Brings the organisation's subscription rows up to date from Stripe, since
 * webhook bodies can arrive late, twice or out of order. A row follows the
 * subscription it names, or the one whose metadata names the row. An
 * organisation pays through one subscription: when several Checkouts all
 * completed, the oldest live subscription stays and the others are cancelled.
 */
export const syncSubscriptionsFromStripe = (organizationId: string) =>
  Effect.gen(function* () {
    const links = yield* LinkStore;
    const rows = (yield* links.subscriptionRowsFor(organizationId)).map((row) => ({ ...row }));
    const customers = [...new Set(rows.map((row) => row.stripe_customer_id).filter((id): id is string => id !== null))];
    const listed: Stripe.Subscription[] = [];
    for (const customer of customers) {
      const page = yield* StripeClient.call((stripe) => stripe.subscriptions.list({ customer, status: "all", limit: 100 }));
      listed.push(...page.data);
    }
    listed.sort((a, b) => a.created - b.created || a.id.localeCompare(b.id));
    const isLive = (subscription: Stripe.Subscription) => LIVE_SUBSCRIPTION_STATUSES.includes(subscription.status);

    for (const subscription of listed) {
      const tracked = rows.find((row) => row.stripe_subscription_id === subscription.id);
      if (tracked) {
        if (tracked.status !== subscription.status) {
          yield* links.setSubscriptionState(tracked.id, subscription.id, subscription.status);
          tracked.status = subscription.status;
        }
        continue;
      }
      const owner = rows.find((row) => row.id === subscription.metadata?.subscriptionId);
      if (!owner || subscription.metadata?.referenceId !== organizationId) continue;
      const current = listed.find((candidate) => candidate.id === owner.stripe_subscription_id);
      if (current && (isLive(current) || !isLive(subscription))) continue;
      yield* links.setSubscriptionState(owner.id, subscription.id, subscription.status);
      owner.stripe_subscription_id = subscription.id;
      owner.status = subscription.status;
    }

    const ours = listed.filter(
      (subscription) =>
        isLive(subscription) &&
        (rows.some((row) => row.stripe_subscription_id === subscription.id) || subscription.metadata?.referenceId === organizationId),
    );
    const kept = ours.find((subscription) => rows.some((row) => row.stripe_subscription_id === subscription.id)) ?? ours[0];
    for (const duplicate of ours) {
      if (duplicate === kept) continue;
      const cancelled = yield* StripeClient.call((stripe) => stripe.subscriptions.cancel(duplicate.id));
      yield* Effect.logWarning("Cancelled a duplicate Stripe subscription", { organizationId, subscription: duplicate.id });
      const row = rows.find((candidate) => candidate.stripe_subscription_id === duplicate.id);
      if (row) yield* links.setSubscriptionState(row.id, duplicate.id, cancelled.status);
    }
  });

/**
 * Whether the organisation pays, read again from Stripe when D1 says it does
 * not, so a Checkout is never started for an organisation whose subscription
 * webhook has not arrived yet.
 */
export const hasLiveSubscriptionNow = (organizationId: string) =>
  Effect.gen(function* () {
    if (yield* hasLiveSubscription(organizationId)) return true;
    yield* syncSubscriptionsFromStripe(organizationId);
    return yield* hasLiveSubscription(organizationId);
  });

export const authorizeReference = (userId: string, organizationId: string, action: string) =>
  Effect.gen(function* () {
    const links = yield* LinkStore;
    const role = yield* links.membership(organizationId, userId);
    if (role !== "owner" && role !== "admin") return false;
    if (action !== "upgrade-subscription") return true;
    return !(yield* hasLiveSubscriptionNow(organizationId));
  }).pipe(
    Effect.catch((error) => Effect.logWarning("Could not check the organisation's subscription", error).pipe(Effect.as(false))),
  ) satisfies Effect.Effect<boolean, never, AppServices>;

/**
 * Make the organisation's licensed self-hosted item match its active
 * self-hosted links. Adds it, changes its quantity, or removes it at zero.
 * Callers treat failure as non-fatal: the daily cron repairs what is missed.
 */
export const syncSelfHostedItem = (organizationId: string) =>
  Effect.gen(function* () {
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
    const prices = yield* StripeClient.priceIds;
    const current = yield* StripeClient.call((stripe) => stripe.subscriptions.retrieve(stripeSubscriptionId));
    const item = current.items.data.find((line) => isSelfHostedItem(line, prices));
    if (item && quantity === 0) {
      yield* StripeClient.call((stripe) => stripe.subscriptionItems.del(item.id));
    } else if (item && item.quantity !== quantity) {
      yield* StripeClient.call((stripe) => stripe.subscriptionItems.update(item.id, { quantity }));
    } else if (!item && quantity > 0) {
      yield* StripeClient.call((stripe) =>
        stripe.subscriptionItems.create({ subscription: stripeSubscriptionId, price: prices.selfHosted, quantity }),
      );
    }
  }) satisfies Effect.Effect<void, unknown, AppServices>;

export const onSubscriptionComplete = (organizationId: string) =>
  syncSelfHostedItem(organizationId).pipe(
    Effect.catch((error) => Effect.logWarning("Could not sync the self-hosted subscription item", error)),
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

