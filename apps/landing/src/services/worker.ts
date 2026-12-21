/**
 * Builds the services handler and the daily cron from the Worker's bindings.
 * Imported lazily, so prerendered pages never load it.
 */
import { env } from "cloudflare:workers";
import { Effect, Layer } from "effect";
import { HttpRouter } from "effect/http";
import { BurstLimit, Mailer, ServicesConfig, Vendor, VendorTrust } from "./platform";
import { bodyTooLarge, finishApiResponse, ServicesRoutes } from "./server";
import { dailyCron } from "./cron";
import { AccountStore, AuditStore, Database, VendorStore } from "./store";

/** Development has no federated credentials, so it signs with a throwaway key. */
export const IN_MEMORY_VENDOR_KEY = "in-memory";

const shared = Layer.mergeAll(
  Layer.succeed(Database, env.DB),
  Layer.succeed(ServicesConfig, {
    publicUrl: env.PUBLIC_URL,
    appleTeamId: env.APPLE_TEAM_ID,
    operatorEmail: env.OPERATOR_EMAIL,
  }),
  Mailer.layerCloudflare(env.EMAIL, env.EMAIL_FROM),
);

const app = ServicesRoutes.pipe(
  Layer.provide([shared, BurstLimit.layerCloudflare(env.BURST_LIMIT), VendorTrust.layerApple]),
);

// Workers observability already records every request.
const { handler } = HttpRouter.toWebHandler(app, { disableLogger: true });

export async function handleServicesApi(request: Request): Promise<Response> {
  const tooLarge = bodyTooLarge(request);
  if (tooLarge) return tooLarge;
  return finishApiResponse(await handler(request));
}

const vendor =
  env.VENDOR_KEY_ARN === IN_MEMORY_VENDOR_KEY ? Vendor.layerGenerated : Vendor.layerKms(env.AWS, env.VENDOR_KEY_ARN);

/** The daily cron: vendor certificate renewal, the email quota check and cleanup. */
export function runDailyCron(): Promise<void> {
  return Effect.runPromise(
    dailyCron().pipe(
      Effect.provide(Layer.mergeAll(VendorStore.layer, AccountStore.layer, AuditStore.layer)),
      Effect.provide(Layer.mergeAll(shared, vendor)),
    ),
  );
}