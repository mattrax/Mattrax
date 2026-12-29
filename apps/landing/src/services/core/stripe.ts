import { Context, Effect, Layer } from "effect";
import Stripe from "stripe";

export const PRICE_LOOKUP_KEYS = {
  cloudDevice: "mattrax_cloud_device_monthly",
} as const;

export interface StripePriceIds {
  readonly cloudDevice: string;
}

const resolved = new WeakMap<Stripe, Promise<StripePriceIds>>();

async function lookupPriceIds(stripe: Stripe): Promise<StripePriceIds> {
  const prices = await stripe.prices.list({ lookup_keys: [PRICE_LOOKUP_KEYS.cloudDevice], active: true, limit: 10 });
  const cloudDevice = prices.data.find((price) => price.lookup_key === PRICE_LOOKUP_KEYS.cloudDevice);
  if (!cloudDevice) throw new Error(`No active Stripe price has the lookup key ${PRICE_LOOKUP_KEYS.cloudDevice}. Run scripts/stripe-sync.mjs price.`);
  return { cloudDevice: cloudDevice.id };
}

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

export function stripeApiKey(configured: string | undefined, development: boolean): string {
  const key = configured?.trim();
  if (key) return key;
  if (development) return "sk_test_local_placeholder";
  throw new Error("STRIPE_API_KEY is not set.");
}

export class StripeClient extends Context.Service<StripeClient, Stripe>()("mattrax/services/StripeClient") {
  static readonly layer = (apiKey: string) =>
    Layer.succeed(StripeClient, new Stripe(apiKey, { httpClient: Stripe.createFetchHttpClient() }));

  static readonly call = <A>(run: (stripe: Stripe) => Promise<A>) =>
    Effect.gen(function* () {
      const stripe = yield* StripeClient;
      return yield* Effect.tryPromise(() => run(stripe));
    });
}
