/**
 * Builds the services API handler from the Worker's bindings. Imported lazily
 * by the middleware so prerendered pages never load it.
 */
import { env } from "cloudflare:workers";
import { Layer } from "effect";
import { HttpRouter } from "effect/http";
import { Mailer, ServicesConfig, Turnstile, Vendor } from "./platform";
import { bodyTooLarge, finishApiResponse, ServicesRoutes } from "./server";
import { Database } from "./store";

const app = ServicesRoutes.pipe(
  Layer.provide([
    Layer.succeed(Database, env.DB),
    Layer.succeed(ServicesConfig, {
      publicUrl: env.PUBLIC_URL,
      turnstileSiteKey: env.TURNSTILE_SITE_KEY,
    }),
    Mailer.layerCloudflare(env.EMAIL, env.EMAIL_FROM),
    Turnstile.layerCloudflare(env.TURNSTILE_SECRET),
    Vendor.layerPem(env.APPLE_VENDOR_CERT, env.APPLE_VENDOR_KEY),
  ]),
);

// Workers observability already records every request.
const { handler } = HttpRouter.toWebHandler(app, { disableLogger: true });

export async function handleServicesApi(request: Request): Promise<Response> {
  const tooLarge = bodyTooLarge(request);
  if (tooLarge) return tooLarge;
  return finishApiResponse(await handler(request));
}
