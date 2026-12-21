/**
 * Hosted Mattrax Cloud tenant endpoints (`/internal/cloud/*`), signed by a
 * Cloud platform key. Hosted links are created active with no Services
 * account, bill through Stripe directly, and always stay usable on the free
 * tier.
 */
import { Effect } from "effect";
import { PaymentRequired } from "./api";
import { activateFromSession, setBillingHeader } from "./billing";
import {
  bytesEqual,
  conflict,
  invalidRequest,
  linkNotFound,
  linkRevoked,
  newId,
  normaliseOrigin,
  normaliseTenantName,
  nowSeconds,
  publicKeyFrom,
  servicesUnavailable,
  validLocalTenantId,
} from "./common";
import { LinkStore } from "./link-store";
import type { TenantLink } from "./link-store";
import { ServicesConfig } from "./platform";
import { authenticatePlatform } from "./signed";
import type { SignedRequest } from "./signed";
import { keyFingerprint } from "./signing";
import { AuditStore } from "./store";
import { Stripe } from "./stripe";
import type { StripeError } from "./stripe";

const MINUTE = 60;
const DAY = 24 * 60 * MINUTE;
/** Stripe accepts meter events up to 35 days in the past. */
export const METER_EVENT_LOOKBACK_DAYS = 35;
export const CLOUD_METER_EVENT_NAME = "mattrax_cloud_active_devices";

const logStripe = (what: string) => (error: StripeError) => Effect.logError(`Stripe: ${what} failed`, error.message);

const unavailable = (error: StripeError) =>
  logStripe("a cloud billing call")(error).pipe(
    Effect.andThen(Effect.fail(servicesUnavailable("Stripe is unavailable. Try again later."))),
  );

const cloudBillingRequired = () =>
  new PaymentRequired({
    code: "billing_required",
    message: "This Cloud tenant has no billing subscription. Add billing first.",
  });

const audit = (event: string, link: { id: string } | null, actor: string, metadata: Record<string, string | null> = {}) =>
  Effect.gen(function* () {
    const store = yield* AuditStore;
    yield* store.record({ id: newId("ae"), actor, event, linkId: link?.id ?? null, metadata }, yield* nowSeconds);
  });

const findHosted = (id: string) =>
  Effect.gen(function* () {
    const link = yield* (yield* LinkStore).getHosted(id);
    if (!link) return yield* linkNotFound();
    return link;
  });

/** Record the optional server version header on a known link. */
const recordVersion = (link: TenantLink, signed: SignedRequest) =>
  Effect.gen(function* () {
    if (!signed.serverVersion) return;
    const links = yield* LinkStore;
    yield* links.setServerVersion(link.id, signed.serverVersion);
  });

export interface CreateHostedLinkInput {
  readonly public_key: string;
  readonly local_tenant_id: string;
  readonly tenant_name: string;
  readonly server_origin: string;
  readonly server_version: string;
}

/** `POST /internal/cloud/tenants`: create an active hosted link, idempotently by public key. */
export const createHostedLink = Effect.fn("cloud.createHostedLink")(function* (input: CreateHostedLinkInput) {
  const signed = yield* authenticatePlatform();
  const publicKey = yield* publicKeyFrom(input.public_key);
  const tenantName = normaliseTenantName(input.tenant_name);
  const origin = normaliseOrigin(input.server_origin);
  if (!tenantName) return yield* invalidRequest("tenant_name must be 1-64 printable characters.");
  if (!origin) return yield* invalidRequest("server_origin must be an http(s) origin.");
  if (!validLocalTenantId(input.local_tenant_id)) return yield* invalidRequest("local_tenant_id is invalid.");

  const links = yield* LinkStore;
  const inUse = () => conflict("public_key_in_use", "This key belongs to another tenant link. Generate a new key.");
  const existing = yield* links.getByPublicKey(publicKey);
  if (existing) {
    if (existing.kind !== "hosted" || existing.status === "revoked") return yield* inUse();
    yield* setBillingHeader(existing);
    if (signed.serverVersion) yield* recordVersion(existing, signed);
    return { link_id: existing.id };
  }

  const now = yield* nowSeconds;
  const id = newId("tl");
  const created = yield* links
    .createHosted(
      {
        id,
        localTenantId: input.local_tenant_id,
        tenantName,
        serverOrigin: origin,
        serverVersion: input.server_version.slice(0, 64),
        publicKey,
      },
      now,
    )
    .pipe(Effect.catchDefect(() => Effect.fail(conflict("public_key_in_use", "This key belongs to another tenant link. Generate a new key."))));
  if (!created) {
    const raced = yield* links.getByPublicKey(publicKey);
    if (raced && raced.kind === "hosted" && raced.status !== "revoked") {
      yield* setBillingHeader(raced);
      if (signed.serverVersion) yield* recordVersion(raced, signed);
      return { link_id: raced.id };
    }
    return yield* inUse();
  }
  yield* setBillingHeader({ kind: "hosted", stripeStatus: null });
  yield* audit("link_created", { id }, "platform", { server_origin: origin });
  return { link_id: id };
});

/** The Stripe customer for a hosted link, created once with no account email. */
const ensureHostedCustomer = Effect.fn("cloud.ensureCustomer")(function* (link: TenantLink) {
  if (link.stripeCustomerId) return link.stripeCustomerId;
  const stripe = yield* Stripe;
  const links = yield* LinkStore;
  // The idempotency key and the guarded UPDATE together mean two requests cannot leave two customers.
  const customer = yield* stripe.createCustomer(
    { email: null, metadata: { link_id: link.id } },
    `customer:${link.id}`,
  );
  yield* links.setHostedCustomer(link.id, customer.id);
  return (yield* links.getHosted(link.id))?.stripeCustomerId ?? customer.id;
});

/** `POST /internal/cloud/tenants/:id/checkout`: reuse an open session or start a new one. */
export const createHostedCheckout = Effect.fn("cloud.createHostedCheckout")(function* (id: string) {
  const signed = yield* authenticatePlatform();
  const links = yield* LinkStore;
  const link = yield* findHosted(id);
  yield* setBillingHeader(link);
  if (link.status === "revoked") return yield* linkRevoked();
  if (signed.serverVersion) yield* recordVersion(link, signed);

  const stripe = yield* Stripe;
  const config = yield* ServicesConfig;
  const now = yield* nowSeconds;
  const program = Effect.gen(function* () {
    if (link.checkoutSessionId) {
      const open = yield* stripe.getCheckoutSession(link.checkoutSessionId);
      if (open.status === "open" && open.url) return open.url;
      if (open.status === "complete") {
        yield* activateFromSession(open);
        const fresh = yield* links.getHosted(link.id);
        if (fresh) yield* setBillingHeader(fresh);
        return link.serverOrigin;
      }
    }
    const customer = yield* ensureHostedCustomer(link);
    const session = yield* stripe.createCheckoutSession({
      customer,
      price: config.stripePriceCloudDevice,
      linkId: link.id,
      quantity: null,
      trialDays: null,
      expiresAt: now + 50 * MINUTE,
      successUrl: link.serverOrigin,
      cancelUrl: link.serverOrigin,
    });
    if (yield* links.setCheckoutSession(link.id, link.checkoutSessionId, session.id)) {
      if (!session.url) return yield* servicesUnavailable("Could not start Checkout. Try again.");
      return session.url;
    }
    // A concurrent request stored its own session first: use that one and retire ours.
    yield* stripe.expireCheckoutSession(session.id);
    const stored = (yield* links.getHosted(link.id))?.checkoutSessionId;
    const winner = stored ? yield* stripe.getCheckoutSession(stored) : null;
    if (winner?.status === "open" && winner.url) return winner.url;
    return yield* servicesUnavailable("Could not start Checkout. Try again.");
  });
  const url = yield* program.pipe(Effect.catchTag("StripeError", unavailable));
  return { checkout_url: url };
});

/** `POST /internal/cloud/tenants/:id/portal`: a Customer Portal session returning to the tenant's origin. */
export const createHostedPortal = Effect.fn("cloud.createHostedPortal")(function* (id: string) {
  const signed = yield* authenticatePlatform();
  const link = yield* findHosted(id);
  yield* setBillingHeader(link);
  if (link.status === "revoked") return yield* linkRevoked();
  if (signed.serverVersion) yield* recordVersion(link, signed);

  const stripe = yield* Stripe;
  const customer = yield* ensureHostedCustomer(link).pipe(Effect.catchTag("StripeError", unavailable));
  const portal = yield* stripe
    .createPortalSession({ customer, returnUrl: link.serverOrigin })
    .pipe(Effect.catchTag("StripeError", unavailable));
  return { url: portal.url };
});

export interface HostedRekeyInput {
  readonly public_key: string;
  readonly replaces: string;
}

/** `POST /internal/cloud/tenants/:id/rekey`: swap the device key if `replaces` still matches. */
export const rekeyHostedLink = Effect.fn("cloud.rekeyHosted")(function* (id: string, input: HostedRekeyInput) {
  const links = yield* LinkStore;
  const publicKey = yield* publicKeyFrom(input.public_key);
  const signed = yield* authenticatePlatform();
  if (!/^sha256:[0-9a-f]{64}$/.test(input.replaces)) {
    return yield* invalidRequest("replaces must be the sha256 fingerprint of the key being replaced.");
  }
  const link = yield* findHosted(id);
  yield* setBillingHeader(link);
  if (link.status === "revoked") return yield* linkRevoked();
  if (signed.serverVersion) yield* recordVersion(link, signed);
  // A retry of a successful swap is harmless.
  if (bytesEqual(link.publicKey, publicKey)) return { link_id: link.id };
  const current = yield* Effect.promise(() => keyFingerprint(link.publicKey));
  if (current !== input.replaces) {
    return yield* conflict("key_mismatch", "The key being replaced is not the link's current key.");
  }
  const other = yield* links.getByPublicKey(publicKey);
  if (other) return yield* conflict("public_key_in_use", "This key belongs to another tenant link. Generate a new key.");

  const swapped = yield* links.swapHostedKey(id, link.publicKey, publicKey, signed.serverVersion);
  if (!swapped) {
    const fresh = yield* links.getHosted(id);
    if (!fresh) return yield* linkNotFound();
    yield* setBillingHeader(fresh);
    if (fresh.status === "revoked") return yield* linkRevoked();
    if (bytesEqual(fresh.publicKey, publicKey)) return { link_id: id };
    const freshFingerprint = yield* Effect.promise(() => keyFingerprint(fresh.publicKey));
    if (freshFingerprint !== input.replaces) {
      return yield* conflict("key_mismatch", "The key being replaced is not the link's current key.");
    }
    return yield* conflict("public_key_in_use", "This key belongs to another tenant link. Generate a new key.");
  }
  yield* audit("link_rekeyed", link, "platform", { replaces: input.replaces });
  return { link_id: id };
});

export interface ReportHostedUsageInput {
  readonly period_start: number;
  readonly active_devices: number;
}

/** `PUT /internal/cloud/tenants/:id/usage`: report the active device count to Stripe's meter. */
export const reportHostedUsage = Effect.fn("cloud.reportUsage")(function* (id: string, input: ReportHostedUsageInput) {
  const signed = yield* authenticatePlatform();
  const links = yield* LinkStore;
  const stripe = yield* Stripe;
  const link = yield* findHosted(id);
  yield* setBillingHeader(link);
  if (link.status === "revoked") return yield* linkRevoked();
  if (signed.serverVersion) yield* recordVersion(link, signed);
  if (!Number.isSafeInteger(input.active_devices) || input.active_devices < 0) {
    return yield* invalidRequest("active_devices must be a non-negative integer.");
  }
  if (!Number.isSafeInteger(input.period_start)) {
    return yield* invalidRequest("period_start must be an integer Unix timestamp.");
  }
  const subscriptionId = link.stripeSubscriptionId;
  if (!subscriptionId) return yield* cloudBillingRequired();

  const program = Effect.gen(function* () {
    const subscription = yield* stripe.getSubscription(subscriptionId);
    if (!subscription) return yield* cloudBillingRequired();
    if (link.stripeStatus !== subscription.status) {
      yield* links.setStripeStatus(link.id, subscription.id, subscription.status);
    }
    yield* setBillingHeader({ kind: "hosted", stripeStatus: subscription.status });
    const currentStart = subscription.current_period_start;
    const currentEnd = subscription.current_period_end;
    if (currentStart === null || currentEnd === null) {
      return yield* servicesUnavailable("Stripe did not return the subscription's billing period.");
    }
    const periodStart = input.period_start;
    if (periodStart > currentStart || periodStart < currentStart - METER_EVENT_LOOKBACK_DAYS * DAY) {
      return yield* invalidRequest(
        "period_start must be the current period start, or an earlier start within the last 35 days.",
      );
    }
    const now = yield* nowSeconds;
    // An earlier period ended when the current one began.
    const periodEnd = periodStart === currentStart ? currentEnd : currentStart;
    const timestamp = Math.min(now, periodEnd - 1);
    const customer = subscription.customer || link.stripeCustomerId;
    if (!customer) return yield* servicesUnavailable("Stripe did not return a customer for the subscription.");
    yield* stripe.reportMeterEvent({
      event_name: CLOUD_METER_EVENT_NAME,
      payload: { stripe_customer_id: customer, value: input.active_devices },
      identifier: `${link.id}:${periodStart}:${now}`,
      timestamp,
    });
    return { period_start: currentStart, period_end: currentEnd };
  });
  return yield* program.pipe(Effect.catchTag("StripeError", unavailable));
});
