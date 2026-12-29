import { env, exports, waitUntil } from "cloudflare:workers";
import { Layer } from "effect";
import Stripe from "stripe";
import { createServicesApp } from "./app";
import { Connections } from "../tenancy/connections";
import { APPLE_TEAM_ID, OPERATOR_EMAIL } from "../base/constants";
import { BurstLimit, Entropy, KeyAudit, Mailer, ServicesConfig, Vendor, VendorTrust } from "../platform/platform";
import { StripeClient, stripeApiKey } from "../platform/stripe";
import { Database } from "../platform/store";

/** Development has no federated credentials, so it signs with a throwaway key. */
export const IN_MEMORY_VENDOR_KEY = "in-memory";

const inMemoryVendor = env.VENDOR_KEY_ARN === IN_MEMORY_VENDOR_KEY;
const vendor = inMemoryVendor ? Vendor.layerGenerated : Vendor.layerKms(env.AWS, env.VENDOR_KEY_ARN);
const keyAudit = inMemoryVendor ? KeyAudit.layerNone : KeyAudit.layerCloudTrail(env.AWS, env.VENDOR_KEY_ARN);
const mailer = inMemoryVendor ? Mailer.layerConsole : Mailer.layerSes(env.AWS);

const freeDevices = (value: string | undefined) => {
  const parsed = Number(value);
  return value !== undefined && value.trim() !== "" && Number.isSafeInteger(parsed) && parsed >= 0 ? parsed : 5;
};

const config = {
  publicUrl: env.PUBLIC_URL,
  appleTeamId: APPLE_TEAM_ID,
  operatorEmail: OPERATOR_EMAIL,
  vendorKeyArn: env.VENDOR_KEY_ARN,
  hostedServerKeys: JSON.parse(env.HOSTED_SERVER_KEYS) as ServicesConfig["Service"]["hostedServerKeys"],
  freeDevices: freeDevices(env.FREE_DEVICES),
};

const stripe = new Stripe(stripeApiKey(env.STRIPE_API_KEY, inMemoryVendor), { httpClient: Stripe.createFetchHttpClient() });

const app = createServicesApp({
  infrastructure: Layer.mergeAll(
    Layer.succeed(Database, env.DB),
    Layer.succeed(ServicesConfig, config),
    Entropy.layerCrypto,
    Layer.succeed(StripeClient, stripe),
    mailer,
    vendor,
    keyAudit,
    VendorTrust.layerApple,
    BurstLimit.layerCloudflare(env.BURST_LIMIT),
    Connections.layer((keyId) => exports.ServerConnection.getByName(keyId)),
  ),
  authDatabase: env.DB,
  publicUrl: env.PUBLIC_URL,
  secret: env.BETTER_AUTH_SECRET,
  rateLimit: async (key, strict) => {
    const binding = strict ? env.AUTH_STRICT : env.AUTH_LIMIT;
    const outcome = await binding.limit({ key }).catch(() => ({ success: false }));
    return outcome.success;
  },
  waitUntil,
});

export const servicesApp = () => app;

export function handleServicesApi(request: Request): Promise<Response> {
  return app.handle(request);
}

export function runDailyCron(): Promise<void> {
  return app.dailyCron();
}
