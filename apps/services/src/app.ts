import { Effect, Layer } from "effect";
import type { Schema } from "effect";
import { FetchHttpClient, HttpRouter, HttpServerResponse } from "effect/http";
import type { PlanLimitsConfig } from "@mattrax/enterprise-core/plan-limits-config";
import { StripeService } from "@mattrax/effect-stripe";
import {
  billingWebhookRoutes,
  hostedBillingRoutes,
  licenseBillingRoutes,
  entitlementTargetProblem,
  makeEntitlementSync,
  ServicesDbService,
  servicesSchema,
  tenantEntitlement,
} from "@mattrax/enterprise-billing";
import type { ServicesDb } from "@mattrax/enterprise-billing";
import { postHogProxyRoutes } from "./ingest.ts";
import type { PostHogProxyConfig } from "./ingest.ts";
import { apnsIdentityRoutes } from "./apnsIdentity.ts";
import type { ApnsIdentityConfig } from "./apnsIdentity.ts";
import { deploymentIdentityRoutes } from "./deploymentIdentity.ts";

const json = (body: Schema.Json, status = 200) => HttpServerResponse.jsonUnsafe(body, { status });

export type ServicesAppConfig = {
  /** The D1-backed billing database, or a test database providing the same handle. */
  readonly dbLayer: Layer.Layer<ServicesDbService, unknown, never>;
  readonly stripeKey?: string;
  readonly servicesToken?: string;
  readonly cloudUrl?: string;
  /** Development-only opt-in for a plaintext loopback `cloudUrl`. */
  readonly allowInsecureCloudUrl?: boolean;
  readonly deviceMonthlyPriceId?: string;
  readonly licensePriceId?: string;
  readonly webhookSecret?: string;
  readonly planLimits?: PlanLimitsConfig;
  /** Test seam for entitlement pushes; production uses the platform fetch. */
  readonly fetch?: typeof globalThis.fetch;
  readonly postHogProxy: PostHogProxyConfig;
  /** Vendor-signed APNs identity signing for self-hosted deployments. */
  readonly apnsIdentity?: ApnsIdentityConfig;
};

/**
 * Billing, licence and PostHog-proxy routes for the services Worker.
 *
 * APNs is deliberately absent: the relay remains on the legacy Node service
 * until the push queue moves into the main application binary. This entrypoint
 * therefore has no Node HTTP/2, no outbound APNs transport and no Node
 * teardown.
 */
export const makeServicesLayer = (config: ServicesAppConfig) => {
  const fetchLayer = config.fetch
    ? FetchHttpClient.layer.pipe(Layer.provide(Layer.succeed(FetchHttpClient.Fetch, config.fetch)))
    : FetchHttpClient.layer;
  const stripe = config.stripeKey ? StripeService.make(config.stripeKey) : undefined;
  const stripeLayer = stripe ? Layer.succeed(StripeService, stripe) : Layer.empty;
  const cloudUrl = config.cloudUrl;
  const servicesToken = config.servicesToken;
  const allowInsecureHttp = config.allowInsecureCloudUrl
    ? ("development-only" as const)
    : undefined;
  const entitlementSync =
    cloudUrl && servicesToken
      ? (() => {
          const problem = entitlementTargetProblem(
            cloudUrl,
            allowInsecureHttp === undefined ? {} : { allowInsecureHttp },
          );

          if (problem) throw new Error(problem);

          return makeEntitlementSync({
            url: cloudUrl,
            token: servicesToken,
            ...(allowInsecureHttp === undefined ? {} : { allowInsecureHttp }),
          });
        })()
      : undefined;

  const onApplied = (
    result: { readonly tenantId?: string; readonly licenseId?: string },
    db: ServicesDb,
  ) =>
    Effect.gen(function* () {
      if (!result.tenantId || !entitlementSync) return;

      const subscription = yield* tenantEntitlement(db, result.tenantId);

      if (!subscription)
        return yield* Effect.fail(new Error("Billing entitlement is missing its subscription."));

      yield* entitlementSync({
        organizationId: result.tenantId,
        plan: subscription.plan,
        status: subscription.status,
        revision: subscription.revision,
      });
    });

  const health = Effect.succeed(
    json({
      status: "ok",
      role: "worker",
      billing: Boolean(config.stripeKey),
      licenseBilling: Boolean(config.stripeKey && config.licensePriceId),
      apns: false,
      apnsIdentity: Boolean(
        config.apnsIdentity?.vendorCertificatePem && config.apnsIdentity.vendorPrivateKeyPem,
      ),
      ingest:
        config.postHogProxy.enabled &&
        Boolean(config.postHogProxy.apiKey) &&
        Boolean(config.postHogProxy.upstream),
    }),
  );

  const dbHealth = Effect.gen(function* () {
    const db = yield* ServicesDbService;
    const rows = yield* db
      .select({ id: servicesSchema.deploymentLicense.id })
      .from(servicesSchema.deploymentLicense)
      .limit(1);

    return json({ status: "ok", licenses: rows.length });
  });

  const routes = Layer.mergeAll(
    // The service origin is machine-facing; people who land here go to the app.
    HttpRouter.add("GET", "/", HttpServerResponse.redirect("https://mattrax.app", { status: 302 })),
    HttpRouter.add("GET", "/health", () => health),
    HttpRouter.add("GET", "/health/db", () => dbHealth),
    licenseBillingRoutes({ priceId: config.licensePriceId }),
    hostedBillingRoutes({
      token: config.servicesToken,
      priceId: config.deviceMonthlyPriceId,
      planLimits: config.planLimits,
    }),
    billingWebhookRoutes({
      webhookSecret: config.webhookSecret,
      deviceMonthlyPriceId: config.deviceMonthlyPriceId,
      onApplied,
    }),
    postHogProxyRoutes(config.postHogProxy),
    apnsIdentityRoutes(config.apnsIdentity ?? {}),
    deploymentIdentityRoutes(),
  );

  return routes.pipe(
    Layer.provideMerge(config.dbLayer),
    Layer.provideMerge(stripeLayer),
    Layer.provideMerge(fetchLayer),
  );
};

/** Build one Web handler for a Worker environment. */
export const createServicesHandler = (config: ServicesAppConfig) =>
  HttpRouter.toWebHandler(makeServicesLayer(config) as Layer.Layer<unknown, unknown>, {
    disableLogger: true,
  });
