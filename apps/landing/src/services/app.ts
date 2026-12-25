import type { DatabaseSync } from "node:sqlite";
import { oauthProviderOpenIdConfigMetadata } from "@better-auth/oauth-provider";
import { Clock, Context, Effect, Layer, References } from "effect";
import { HttpRouter } from "effect/http";
import { createAuth } from "./auth";
import { AuthInstance } from "./auth-instance";
import { dailyCron } from "./cron";
import type { Connections } from "./connections";
import type { Handled } from "./connection";
import { handleServerRequest, serverConnected, serverDisconnected, serverSeen } from "./server-messages";
import { TenantStore } from "./tenant-store";
import type { BurstLimit, Entropy, KeyAudit, Mailer, OriginProbe, ServicesConfig, Vendor, VendorTrust } from "./platform";
import type { AppServices } from "./runtime";
import { bodyTooLarge, finishApiResponse, ServicesRoutes } from "./server";
import type { StripeClient } from "./stripe";
import { VendorStore } from "./store";
import type { Database } from "./store";

export type Infrastructure = Database | ServicesConfig | Entropy | StripeClient | Mailer | Vendor | KeyAudit | VendorTrust | BurstLimit | Connections | OriginProbe;

export interface ServicesAppOptions {
  readonly infrastructure: Layer.Layer<Infrastructure>;
  readonly authDatabase: D1Database | DatabaseSync;
  readonly publicUrl: string;
  readonly secret: string;
  readonly rateLimit: (key: string, strict: boolean) => Promise<boolean>;
  readonly waitUntil: (promise: Promise<unknown>) => void;
  readonly clock?: Clock.Clock;
  /** Drops log output, for tests that inject failures on purpose. */
  readonly quiet?: boolean;
}

export function createServicesApp(options: ServicesAppOptions) {
  const services = Layer.mergeAll(TenantStore.layer, VendorStore.layer).pipe(Layer.provideMerge(options.infrastructure));
  const clock = options.clock;
  const withClock = <A, E, R>(effect: Effect.Effect<A, E, R>) => {
    const timed = clock ? Effect.provideService(effect, Clock.Clock, clock) : effect;
    return options.quiet ? Effect.provideService(timed, References.MinimumLogLevel, "None") : timed;
  };

  const run = <A, E>(effect: Effect.Effect<A, E, AppServices>) => Effect.runPromise(withClock(effect.pipe(Effect.provide(services))));

  const auth = createAuth({
    db: options.authDatabase,
    publicUrl: options.publicUrl,
    secret: options.secret,
    run,
    rateLimit: options.rateLimit,
    waitUntil: options.waitUntil,
    quiet: options.quiet ?? false,
  });

  const app = ServicesRoutes.pipe(Layer.provide(Layer.merge(services, Layer.succeed(AuthInstance, auth))));
  const { handler } = HttpRouter.toWebHandler(app, { disableLogger: true });
  const requestContext = Context.empty().pipe(
    (context) => (clock ? Context.add(context, Clock.Clock, clock) : context),
    (context) => (options.quiet ? Context.add(context, References.MinimumLogLevel, "None") : context),
  );

  const handle = async (request: Request): Promise<Response> => {
    const { pathname } = new URL(request.url);
    if (pathname.startsWith("/services/auth/")) return auth.handler(request);
    if (pathname === "/.well-known/openid-configuration") return oauthProviderOpenIdConfigMetadata(auth)(request);
    const tooLarge = bodyTooLarge(request);
    if (tooLarge) return tooLarge;
    return finishApiResponse(await handler(request, requestContext));
  };

  const server = {
    connected: (keyId: string, publicKey: string, ip: string | null) => run(serverConnected(keyId, publicKey, ip)),
    disconnected: (keyId: string) => run(serverDisconnected(keyId)),
    seen: (keyId: string) => run(serverSeen(keyId)),
    handle: async (keyId: string, type: string, body: unknown, context: { readonly reserveApns: () => Promise<boolean>; readonly ip: string | null }): Promise<Handled> => {
      const result = await run(handleServerRequest(keyId, type, body, { reserveApns: Effect.promise(context.reserveApns), ip: context.ip }));
      const after = result.after;
      return after === undefined ? { reply: result.reply, followUps: result.followUps } : { reply: result.reply, followUps: result.followUps, after: () => run(after) };
    },
  };

  return { auth, run, handle, server, dailyCron: () => run(dailyCron()) };
}

export type ServicesApp = ReturnType<typeof createServicesApp>;
