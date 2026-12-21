/**
 * Billing for tenant links. Stripe is the source of truth: the Worker caches
 * only the subscription ID, its status and the open Checkout session, and
 * never stores a status from an event body, since Stripe can deliver events
 * late or out of order. Every status it stores comes from a fresh fetch.
 */
import { Effect } from "effect";
import { HttpEffect, HttpServerResponse } from "effect/http";
import { ACCOUNT_PAGE_PATH, AUTHORIZE_PAGE_PATH, tenantPagePath } from "./paths";
import { ServicesConfig } from "./platform";
import { LinkStore } from './link-store';
import type { BillingAccount, TenantLink } from './link-store';
import { AuditStore } from "./store";
import { Stripe, verifyStripeSignature } from './stripe';
import type { StripeCheckoutSession, StripeError, StripeSubscription } from './stripe';
import { HEADER_BILLING_STATUS } from "./signing";
import { billingRequired, HOUR, invalidRequest, MINUTE, newId, nowSeconds, servicesUnavailable } from "./common";

/** Self-hosted tenants get this many free days when they first link. */
export const FREE_DAYS = 30;
/** A refused server can make the Worker refetch from Stripe at most this often. */
export const STRIPE_RECHECK_SECONDS = MINUTE;

/** A subscription is live until Stripe has finished with it. */
export const isLive = (status: string | null): boolean =>
  status !== null && status !== "canceled" && status !== "incomplete_expired";

/** Self-hosted links may use Services while trialing, active or past due. Anything else, including statuses we do not know, is refused. */
export function billingAllowed(link: Pick<TenantLink, "kind" | "stripeStatus">): boolean {
  if (link.kind === "hosted") return true;
  return link.stripeStatus === "trialing" || link.stripeStatus === "active" || link.stripeStatus === "past_due";
}

/** The `Mattrax-Billing-Status` header for a link. Hosted links that do not pay are on the free tier. */
export function billingHeader(link: Pick<TenantLink, "kind" | "stripeStatus">): string {
  if (link.kind === "hosted") {
    return link.stripeStatus === "active" || link.stripeStatus === "past_due" ? link.stripeStatus : "free";
  }
  return link.stripeStatus ?? "none";
}

/** Put the link's billing status on whatever response this request ends with. */
export const setBillingHeader = (link: Pick<TenantLink, "kind" | "stripeStatus">) =>
  HttpEffect.appendPreResponseHandler((_request, response) =>
    Effect.succeed(HttpServerResponse.setHeader(response, HEADER_BILLING_STATUS, billingHeader(link))),
  );

const logStripe = (what: string) => (error: StripeError) => Effect.logError(`Stripe: ${what} failed`, error.message);

const unavailable = (error: StripeError) =>
  logStripe("a call")(error).pipe(Effect.andThen(Effect.fail(servicesUnavailable("Stripe is unavailable. Try again later."))));

const audit = (event: string, linkId: string | null, actor: string, metadata: Record<string, string | null> = {}) =>
  Effect.gen(function* () {
    const store = yield* AuditStore;
    yield* store.record({ id: newId("ae"), actor, event, linkId, metadata }, yield* nowSeconds);
  });

/**
 * Store what Stripe says about a subscription, for whichever link its
 * metadata names. Cancels it at once if that link is missing or revoked, or
 * already has another live subscription, so a tenant never pays twice.
 */
export const syncSubscription = Effect.fn("billing.syncSubscription")(function* (subscription: StripeSubscription) {
  const links = yield* LinkStore;
  const stripe = yield* Stripe;
  const linkId = subscription.metadata.link_id;
  if (!linkId) return;
  const link = yield* links.get(linkId);
  const live = isLive(subscription.status);

  if (!link || link.status === "revoked") {
    if (link && link.stripeSubscriptionId === subscription.id) {
      yield* links.setStripeStatus(link.id, subscription.id, subscription.status);
      // Revocation sets this too; repeating it repairs a failed call.
      if (live && !subscription.cancel_at_period_end) yield* stripe.cancelAtPeriodEnd(subscription.id);
      return;
    }
    if (!live) return;
    yield* stripe.cancelSubscription(subscription.id);
    yield* audit("subscription_cancelled", link ? linkId : null, "stripe", { subscription: subscription.id, reason: link ? "revoked" : "orphan" });
    return;
  }
  if (link.stripeSubscriptionId === subscription.id) {
    yield* links.setStripeStatus(link.id, subscription.id, subscription.status);
    return;
  }
  // A finished subscription that is not the link's changes nothing; a pending link waits for its Checkout session.
  if (!live || link.status === "pending") return;
  if (link.stripeSubscriptionId) {
    const current = yield* stripe.getSubscription(link.stripeSubscriptionId);
    if (current && isLive(current.status)) {
      yield* stripe.cancelSubscription(subscription.id);
      yield* audit("subscription_cancelled", link.id, "stripe", { subscription: subscription.id, reason: "duplicate" });
      return;
    }
  }
  yield* links.setSubscription(link.id, link.stripeSubscriptionId, subscription.id, subscription.status);
});

/**
 * Activate a link from its completed Checkout session, storing the
 * subscription and its current status so the link is billable from its first
 * call. Idempotent: the return page and the webhook may both arrive.
 */
export const activateFromSession = Effect.fn("billing.activateFromSession")(function* (session: StripeCheckoutSession) {
  const links = yield* LinkStore;
  const stripe = yield* Stripe;
  const linkId = session.client_reference_id;
  if (session.status !== "complete" || !session.subscription || !linkId) return;
  const subscription = yield* stripe.getSubscription(session.subscription);
  if (!subscription) return;
  const link = yield* links.get(linkId);
  const eligible =
    link &&
    link.status !== "revoked" &&
    link.checkoutSessionId === session.id &&
    (link.kind === "hosted" || (link.kind === "self_hosted" && link.accountId !== null));
  if (!eligible) {
    // Already activated, or for a link that is gone or revoked.
    return yield* syncSubscription(subscription);
  }
  if (link.stripeSubscriptionId && link.stripeSubscriptionId !== subscription.id) {
    const current = yield* stripe.getSubscription(link.stripeSubscriptionId);
    if (current && isLive(current.status)) {
      yield* stripe.cancelSubscription(subscription.id);
      yield* links.clearCheckoutSession(link.id, session.id);
      yield* audit("subscription_cancelled", link.id, "stripe", { subscription: subscription.id, reason: "duplicate" });
      return;
    }
  }
  if (yield* links.activate(link.id, session.id, subscription.id, subscription.status)) {
    yield* audit(link.kind === "hosted" || link.status === "active" ? "subscription_started" : "link_activated", link.id, "stripe", {
      subscription: subscription.id,
    });
  }
});

/**
 * Before refusing for billing, fetch the subscription again (or, before
 * there is one, the Checkout session), at most once a minute per link, so a
 * refused server that keeps calling cannot burn the shared Stripe rate limit.
 */
const refreshBilling = Effect.fn("billing.refresh")(function* (link: TenantLink) {
  const links = yield* LinkStore;
  const stripe = yield* Stripe;
  const now = yield* nowSeconds;
  if (!(yield* links.claimStripeCheck(link.id, now, STRIPE_RECHECK_SECONDS))) return;
  if (link.stripeSubscriptionId) {
    const subscription = yield* stripe.getSubscription(link.stripeSubscriptionId);
    if (subscription) yield* syncSubscription(subscription);
    else yield* links.setStripeStatus(link.id, link.stripeSubscriptionId, "canceled");
  } else if (link.checkoutSessionId) {
    yield* activateFromSession(yield* stripe.getCheckoutSession(link.checkoutSessionId));
  }
});

/** Refuse a self-hosted link without a usable subscription with 402 `billing_required`. */
export const requireBilling = Effect.fn("billing.require")(function* (link: TenantLink) {
  if (billingAllowed(link)) return link;
  const links = yield* LinkStore;
  yield* refreshBilling(link).pipe(Effect.catchTag("StripeError", logStripe("refreshing billing")));
  const fresh = (yield* links.get(link.id)) ?? link;
  yield* setBillingHeader(fresh);
  if (fresh.status === "active" && billingAllowed(fresh)) return fresh;
  return yield* billingRequired();
});

/**
 * A pending link past its expiry is gone, unless its Checkout session
 * completed in the meantime: then it activates. Returns the link if it is
 * now active.
 */
export const resolveExpiredLink = Effect.fn("billing.resolveExpired")(function* (link: TenantLink) {
  if (link.status !== "pending" || !link.checkoutSessionId) return null;
  const links = yield* LinkStore;
  const stripe = yield* Stripe;
  const session = yield* stripe.getCheckoutSession(link.checkoutSessionId).pipe(
    Effect.catchTag("StripeError", (error) => logStripe("reading a Checkout session")(error).pipe(Effect.as(null))),
  );
  if (!session) return null;
  yield* activateFromSession(session).pipe(Effect.catchTag("StripeError", logStripe("activating a link")));
  const fresh = yield* links.get(link.id);
  return fresh?.status === "active" ? fresh : null;
});

/** The Stripe customer for an account, created once. */
const ensureCustomer = Effect.fn("billing.ensureCustomer")(function* (account: BillingAccount) {
  if (account.stripeCustomerId) return account.stripeCustomerId;
  const links = yield* LinkStore;
  const stripe = yield* Stripe;
  // The idempotency key and the guarded UPDATE together mean two approvals cannot leave two customers.
  const customer = yield* stripe.createCustomer(
    { email: account.email, metadata: { account_id: account.id } },
    `customer:${account.id}`,
  );
  yield* links.setAccountCustomer(account.id, customer.id);
  return (yield* links.billingAccount(account.id))?.stripeCustomerId ?? customer.id;
});

/**
 * A Checkout URL for the link: its open session if Stripe still reports it
 * open, otherwise a new one. `trial` is for first-time linking, whose session
 * expires 50 minutes after approval; resubscribing gets no free period.
 */
export const checkoutUrl = Effect.fn("billing.checkoutUrl")(function* (
  link: TenantLink,
  account: BillingAccount,
  options: { readonly trial: boolean },
) {
  const links = yield* LinkStore;
  const stripe = yield* Stripe;
  const config = yield* ServicesConfig;
  const now = yield* nowSeconds;
  const base = config.publicUrl.replace(/\/+$/, "");
  const tenantPage = `${base}${tenantPagePath(link.id)}`;

  const program = Effect.gen(function* () {
    if (link.checkoutSessionId) {
      const open = yield* stripe.getCheckoutSession(link.checkoutSessionId);
      if (open.status === "open" && open.url) return open.url;
      if (open.status === "complete") {
        yield* activateFromSession(open);
        return tenantPage;
      }
    }
    const customer = yield* ensureCustomer(account);
    // Stripe needs 30 minutes to 24 hours; approval moved the link's expiry to an hour out.
    const expiresAt = options.trial
      ? Math.max((link.expiresAt ?? now + HOUR) - 10 * MINUTE, now + 31 * MINUTE)
      : now + HOUR;
    const session = yield* stripe.createCheckoutSession({
      customer,
      price: config.stripePriceSelfHosted,
      linkId: link.id,
      quantity: 1,
      trialDays: options.trial ? FREE_DAYS : null,
      expiresAt,
      successUrl: `${base}/services/checkout/return?session_id={CHECKOUT_SESSION_ID}`,
      cancelUrl: options.trial ? `${base}${AUTHORIZE_PAGE_PATH}/${link.id}` : tenantPage,
    });
    if (yield* links.setCheckoutSession(link.id, link.checkoutSessionId, session.id)) {
      if (!session.url) return yield* servicesUnavailable("Could not start Checkout. Try again.");
      return session.url;
    }
    // A concurrent request stored its own session first: use that one and retire ours.
    yield* stripe.expireCheckoutSession(session.id);
    const stored = (yield* links.get(link.id))?.checkoutSessionId;
    const winner = stored ? yield* stripe.getCheckoutSession(stored) : null;
    if (winner?.status === "open" && winner.url) return winner.url;
    return yield* servicesUnavailable("Could not start Checkout. Try again.");
  });
  return yield* program.pipe(Effect.catchTag("StripeError", unavailable));
});

/** Stripe's success URL: activate the link and send the person to its page. */
export const checkoutReturn = Effect.fn("billing.checkoutReturn")(function* (sessionId: string | null) {
  const stripe = yield* Stripe;
  const fallback = HttpServerResponse.redirect(ACCOUNT_PAGE_PATH, { status: 303 });
  if (!sessionId || !/^cs_[A-Za-z0-9_]{1,250}$/.test(sessionId)) return fallback;
  const session = yield* stripe.getCheckoutSession(sessionId).pipe(
    Effect.catchTag("StripeError", (error) => logStripe("reading a Checkout session")(error).pipe(Effect.as(null))),
  );
  const linkId = session?.client_reference_id;
  if (!session || !linkId) return fallback;
  yield* activateFromSession(session).pipe(Effect.catchTag("StripeError", logStripe("activating a link")));
  const link = yield* (yield* LinkStore).get(linkId);
  if (!link) return fallback;
  const target = link.status === "pending" ? `${AUTHORIZE_PAGE_PATH}/${link.id}` : tenantPagePath(link.id);
  return HttpServerResponse.redirect(target, { status: 303 });
});

/** Revoke a link: keep the row, cancel its subscription at period end and expire any open Checkout session. */
export const revokeLink = Effect.fn("billing.revokeLink")(function* (link: TenantLink, actor: string) {
  const links = yield* LinkStore;
  const stripe = yield* Stripe;
  if (!(yield* links.revoke(link.id))) return false;
  yield* audit("link_revoked", link.id, actor);
  // The link is already revoked; the daily re-sync repairs a failed Stripe call.
  if (link.stripeSubscriptionId) {
    yield* stripe.cancelAtPeriodEnd(link.stripeSubscriptionId).pipe(Effect.catchTag("StripeError", logStripe("cancelling a subscription")));
  }
  if (link.checkoutSessionId) {
    yield* stripe.expireCheckoutSession(link.checkoutSessionId).pipe(Effect.catchTag("StripeError", logStripe("expiring a Checkout session")));
  }
  return true;
});

/** Daily: store every subscription's current status, page by page. */
export const resyncSubscriptions = Effect.fn("billing.resync")(function* () {
  const stripe = yield* Stripe;
  let startingAfter: string | null = null;
  for (;;) {
    const page: { readonly data: readonly StripeSubscription[]; readonly hasMore: boolean } =
      yield* stripe.listSubscriptions(startingAfter);
    for (const subscription of page.data) {
      yield* syncSubscription(subscription).pipe(Effect.catchTag("StripeError", logStripe("syncing a subscription")));
    }
    if (!page.hasMore || page.data.length === 0) return;
    const last = page.data.at(-1);
    if (!last) return;
    startingAfter = last.id;
  }
});
/**
 * `POST /stripe/webhook`. Only the event's type and object ID are trusted
 * from the body; the object itself is fetched again from Stripe. A Stripe
 * failure answers 503, so Stripe retries the event.
 */
export const handleStripeWebhook = Effect.fn("billing.webhook")(function* (payload: string, signatureHeader: string | undefined) {
  const config = yield* ServicesConfig;
  const stripe = yield* Stripe;
  const now = yield* nowSeconds;
  if (!(yield* Effect.promise(() => verifyStripeSignature(payload, signatureHeader, config.stripeWebhookSecret, now)))) {
    return yield* invalidRequest("Stripe-Signature does not verify.");
  }
  type StripeEvent = { type?: unknown; data?: { object?: { id?: unknown } } };
  let event: StripeEvent | null = null;
  try {
    event = JSON.parse(payload) as StripeEvent;
  } catch {
    return yield* invalidRequest("The event is not JSON.");
  }
  const id = event?.data?.object?.id;
  if (typeof id !== "string") return;
  const program = Effect.gen(function* () {
    switch (event?.type) {
      case "checkout.session.completed":
        return yield* activateFromSession(yield* stripe.getCheckoutSession(id));
      case "customer.subscription.created":
      case "customer.subscription.updated":
      case "customer.subscription.deleted": {
        const subscription = yield* stripe.getSubscription(id);
        if (subscription) yield* syncSubscription(subscription);
        return;
      }
    }
  });
  yield* program.pipe(Effect.catchTag("StripeError", unavailable));
});