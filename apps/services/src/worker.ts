import { createRequestAnalytics } from "@mattrax/cloud-services/analytics";
import { createServicesHandler } from "./app.ts";
import { servicesRuntimeConfig } from "./env.ts";
import type { ServicesWorkerEnv } from "./env.ts";
import { ServicesDbService } from "@mattrax/enterprise-billing";

type WorkerContext = {
  readonly waitUntil: (promise: Promise<unknown>) => void;
};

type ServicesHandler = ReturnType<typeof createServicesHandler>;

/**
 * Bindings are stable for an isolate, so build the route layer once per D1
 * binding instead of on every request. Analytics remains request-scoped.
 */
const handlers = new WeakMap<object, ServicesHandler>();

const handlerFor = (env: ServicesWorkerEnv, config: ReturnType<typeof servicesRuntimeConfig>) => {
  const cached = handlers.get(env.DB);

  if (cached) return cached;

  const handler = createServicesHandler({
    dbLayer: ServicesDbService.layerFromD1(env.DB),
    stripeKey: config.stripeKey,
    servicesToken: config.servicesToken,
    cloudUrl: config.cloudUrl,
    allowInsecureCloudUrl: config.allowInsecureCloudUrl,
    deviceMonthlyPriceId: config.deviceMonthlyPriceId,
    licensePriceId: config.licensePriceId,
    webhookSecret: config.webhookSecret,
    planLimits: config.planLimits,
    postHogProxy: {
      enabled: config.postHogProxyEnabled,
      apiKey: config.postHogKey,
      upstream: config.postHogUpstream,
    },
    apnsIdentity: {
      vendorCertificatePem: config.appleVendorCert,
      vendorPrivateKeyPem: config.appleVendorKey,
    },
  });

  handlers.set(env.DB, handler);

  return handler;
};

/**
 * Cloudflare Worker entrypoint for the hosted services.
 *
 * Billing and the PostHog proxy live here. APNs delivery remains on the
 * Railway relay until the push queue is folded into the application binary, so
 * this bundle never imports Node HTTP/2 or the Node APNs transport.
 */
export default {
  async fetch(request: Request, env: ServicesWorkerEnv, ctx: WorkerContext) {
    const config = servicesRuntimeConfig(env);
    const path = new URL(request.url).pathname;
    const analytics = createRequestAnalytics({
      key: config.postHogKey,
      host: config.postHogHost,
      environment: config.postHogEnvironment,
      release: config.release,
      lib: "mattrax-services-worker",
      requestId: crypto.randomUUID(),
      method: request.method,
      path,
      headers: request.headers,
      warn: (message) => console.warn(message),
    });

    const started = Date.now();
    const app = handlerFor(env, config);

    try {
      const response = await app.handler(request);

      if (analytics.enabled && path !== "/health" && path !== "/health/db" && path !== "/") {
        analytics.capture("services_request", {
          status: response.status,
          duration_ms: Date.now() - started,
          outcome:
            response.status >= 500
              ? "server_error"
              : response.status >= 400
                ? "client_error"
                : "ok",
        });
      }

      if (analytics.enabled) ctx.waitUntil(analytics.flush());

      return response;
    } catch (error) {
      if (analytics.enabled) {
        analytics.captureError(error, { status: 500 });
        ctx.waitUntil(analytics.flush());
      }

      throw error;
    }
  },
};
