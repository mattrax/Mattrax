/**
 * Builds the Cloud Services handler and the daily cron from the Worker's
 * bindings. Imported lazily, so prerendered pages never load it.
 */
import { env } from "cloudflare:workers";
import { oauthProviderOpenIdConfigMetadata } from "@better-auth/oauth-provider";
import { Context, Effect, Layer } from "effect";
import { HttpRouter } from "effect/http";
import Stripe from "stripe";
import { createAuth } from "./auth";
import { AuthInstance } from "./auth-instance";
import { APPLE_TEAM_ID, OPERATOR_EMAIL } from "./constants";
import { dailyCron } from "./cron";
import { LinkStore } from "./link-store";
import { BurstLimit, Entropy, KeyAudit, Mailer, ServicesConfig, Vendor, VendorTrust } from "./platform";
import type { AppServices } from "./runtime";
import { bodyTooLarge, finishApiResponse, ServicesRoutes } from "./server";
import { StripeClient } from "./stripe";
import { Database, VendorStore } from "./store";

/** Development has no federated credentials, so it signs with a throwaway key. */
export const IN_MEMORY_VENDOR_KEY = "in-memory";

const inMemoryVendor = env.VENDOR_KEY_ARN === IN_MEMORY_VENDOR_KEY;
const vendor = inMemoryVendor ? Vendor.layerGenerated : Vendor.layerKms(env.AWS, env.VENDOR_KEY_ARN);
const keyAudit = inMemoryVendor ? KeyAudit.layerNone : KeyAudit.layerCloudTrail(env.AWS, env.VENDOR_KEY_ARN);

const config = {
  publicUrl: env.PUBLIC_URL,
  appleTeamId: APPLE_TEAM_ID,
  operatorEmail: OPERATOR_EMAIL,
  vendorKeyArn: env.VENDOR_KEY_ARN,
  stripePriceCloudDevice: env.STRIPE_PRICE_CLOUD_DEVICE,
  stripePriceSelfHosted: env.STRIPE_PRICE_SELF_HOSTED,
  platformKeys: JSON.parse(env.PLATFORM_KEYS) as ServicesConfig["Service"]["platformKeys"],
};

const stripe = new Stripe(env.STRIPE_API_KEY ?? "", { httpClient: Stripe.createFetchHttpClient() });

const infrastructure = Layer.mergeAll(
  Layer.succeed(Database, env.DB),
  Layer.succeed(ServicesConfig, config),
  Entropy.layerCrypto,
  Layer.succeed(StripeClient, stripe),
  Mailer.layerSes(env.AWS),
  vendor,
  keyAudit,
  VendorTrust.layerApple,
  BurstLimit.layerCloudflare(env.BURST_LIMIT),
);

const services = Layer.mergeAll(LinkStore.layer, VendorStore.layer).pipe(Layer.provide(infrastructure), Layer.merge(infrastructure));

const run = <A, E>(effect: Effect.Effect<A, E, AppServices>) => Effect.runPromise(effect.pipe(Effect.provide(services)));

let currentContext: ExecutionContext | undefined;

const auth = createAuth({
  db: env.DB,
  publicUrl: env.PUBLIC_URL,
  secret: env.BETTER_AUTH_SECRET,
  stripe,
  stripeWebhookSecret: env.STRIPE_WEBHOOK_SECRET ?? "",
  prices: { cloudDevice: env.STRIPE_PRICE_CLOUD_DEVICE, selfHosted: env.STRIPE_PRICE_SELF_HOSTED },
  run,
  rateLimit: async (key, strict) => {
    const binding = strict ? env.AUTH_STRICT : env.AUTH_LIMIT;
    const outcome = await binding.limit({ key }).catch(() => ({ success: false }));
    return outcome.success;
  },
  waitUntil: (promise) => currentContext?.waitUntil(promise),
});

const app = ServicesRoutes.pipe(Layer.provide(Layer.merge(services, Layer.succeed(AuthInstance, auth))));

// Workers observability already records every request.
const { handler } = HttpRouter.toWebHandler(app, { disableLogger: true });

export async function handleServicesApi(request: Request, ctx?: ExecutionContext): Promise<Response> {
  currentContext = ctx;
  const { pathname } = new URL(request.url);
  if (pathname.startsWith("/services/auth/")) return auth.handler(request);
  if (pathname === "/.well-known/openid-configuration") return oauthProviderOpenIdConfigMetadata(auth)(request);
  const tooLarge = bodyTooLarge(request);
  if (tooLarge) return tooLarge;
  return finishApiResponse(await handler(request, Context.empty() as never));
}

export function runDailyCron(): Promise<void> {
  return run(dailyCron());
}
