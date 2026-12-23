import { Context, Effect, Layer } from "effect";
import Stripe from "stripe";

/**
 * Stable lookup keys for the two prices. `scripts/stripe-sync.mjs price`
 * creates the prices with them and moves them when a price changes, so the
 * Worker needs no price IDs in its configuration.
 */
export const PRICE_LOOKUP_KEYS = {
  selfHosted: "mattrax_self_hosted_monthly",
  cloudDevice: "mattrax_cloud_device_monthly",
} as const;

export interface StripePriceIds {
  /** The flat per-unit metered price for billable Cloud devices. */
  readonly cloudDevice: string;
  /** The $10 a month licensed price for each self-hosted link. */
  readonly selfHosted: string;
  /** The self-hosted price's product, which also owns the prices it replaced. */
  readonly selfHostedProduct: string;
}

const productId = (product: string | { readonly id: string }) => (typeof product === "string" ? product : product.id);

const resolved = new WeakMap<Stripe, Promise<StripePriceIds>>();

async function lookupPriceIds(stripe: Stripe): Promise<StripePriceIds> {
  const prices = await stripe.prices.list({
    lookup_keys: [PRICE_LOOKUP_KEYS.selfHosted, PRICE_LOOKUP_KEYS.cloudDevice],
    active: true,
    limit: 10,
  });
  const find = (key: string) => prices.data.find((price) => price.lookup_key === key);
  const selfHosted = find(PRICE_LOOKUP_KEYS.selfHosted);
  const cloudDevice = find(PRICE_LOOKUP_KEYS.cloudDevice);
  if (!selfHosted || !cloudDevice) {
    const missing = [selfHosted ? null : PRICE_LOOKUP_KEYS.selfHosted, cloudDevice ? null : PRICE_LOOKUP_KEYS.cloudDevice];
    throw new Error(`No active Stripe price has the lookup key ${missing.filter(Boolean).join(", ")}. Run scripts/stripe-sync.mjs price.`);
  }
  return { cloudDevice: cloudDevice.id, selfHosted: selfHosted.id, selfHostedProduct: productId(selfHosted.product) };
}

/**
 * The price IDs behind the lookup keys, read from Stripe once per isolate and
 * shared by the Better Auth plugin and the Effect code. A failed lookup is
 * forgotten, so the next call asks Stripe again.
 */
export function stripePriceIds(stripe: Stripe): Promise<StripePriceIds> {
  const cached = resolved.get(stripe);
  if (cached) return cached;
  const pending = lookupPriceIds(stripe);
  resolved.set(stripe, pending);
  pending.catch(() => {
    if (resolved.get(stripe) === pending) resolved.delete(stripe);
  });
  return pending;
}

/** Whether a subscription item bills self-hosted links, on the current price or one it replaced. */
export const isSelfHostedItem = (item: Stripe.SubscriptionItem, prices: StripePriceIds) =>
  item.price.id === prices.selfHosted || productId(item.price.product) === prices.selfHostedProduct;

export class StripeClient extends Context.Service<StripeClient, Stripe>()("mattrax/services/StripeClient") {
  static readonly layer = (apiKey: string) =>
    Layer.succeed(StripeClient, new Stripe(apiKey, { httpClient: Stripe.createFetchHttpClient() }));

  static readonly call = <A>(run: (stripe: Stripe) => Promise<A>) =>
    Effect.gen(function* () {
      const stripe = yield* StripeClient;
      return yield* Effect.tryPromise(() => run(stripe));
    });

  static readonly priceIds = StripeClient.call(stripePriceIds);
}
