import { Context, Effect, Layer } from "effect";
import Stripe from "stripe";

export class StripeClient extends Context.Service<StripeClient, Stripe>()("mattrax/services/StripeClient") {
  static readonly layer = (apiKey: string) =>
    Layer.succeed(StripeClient, new Stripe(apiKey, { httpClient: Stripe.createFetchHttpClient() }));

  static readonly call = <A>(run: (stripe: Stripe) => Promise<A>) =>
    Effect.gen(function* () {
      const stripe = yield* StripeClient;
      return yield* Effect.tryPromise(() => run(stripe));
    });
}
