import { Effect, identity as identityEffect, Layer, Schema } from "effect";
import { FetchHttpClient, HttpClient } from "effect/http";
import { BillingInvoicesResponse, BillingSummary } from "@mattrax/enterprise-domain";
import type { BillingOperations } from "./billingService.ts";
import type { BillingTransport } from "./billingHttp.ts";
import { BillingUrl, decodeBillingBody, postBillingJson } from "./billingHttp.ts";
import type { DeploymentRequestSigner } from "./deploymentIdentity.ts";

/**
 * Billing for a self-hosted deployment.
 *
 * The operator pays the Mattrax vendor for the whole deployment. This client
 * forwards the customer-facing operations and usage reports to the cloud
 * deployment, which owns the Stripe account and the subscription. The local
 * deployment never needs Stripe credentials.
 */

export type RemoteBillingOptions = {
  /** Cloud origin, e.g. `https://e.mattrax.app`. */
  readonly url: string;
  /** Deployment license key; sent only in the Authorization header. */
  readonly licenseKey: string;
  /** Public origin of this deployment, used for Stripe return URLs. */
  readonly origin: string;
  /** Optional Ed25519 identity used to sign usage and heartbeat calls. */
  readonly identity?: DeploymentRequestSigner;
  /** Injected fetch seam for tests; production uses the shared HttpClient. */
  readonly fetch?: typeof globalThis.fetch;
  /** Shared Effect transport supplied by the composition root. */
  readonly httpClient?: HttpClient.HttpClient;
};

const fetchClientLayer = (fetchImpl: typeof globalThis.fetch) =>
  FetchHttpClient.layer.pipe(Layer.provide(Layer.succeed(FetchHttpClient.Fetch, fetchImpl)));

export const makeRemoteBillingService = ({
  url,
  licenseKey,
  origin,
  identity,
  fetch,
  httpClient,
}: RemoteBillingOptions): BillingOperations => {
  const transport: BillingTransport = {
    baseUrl: url,
    token: licenseKey,
    invalidUrl: "MATTRAX_SERVICES_URL must be an https: URL",
    unavailable: "The billing service is unavailable. Try again shortly.",
    rejected: "The billing service rejected the request.",
    target: "The billing service",
    notConfiguredOn503: true,
    // The licence server scopes every call to the calling deployment. The
    // public identity travels with the body so the first usage call can
    // register the key before its signature is checked.
    wrap: (body: Readonly<Record<string, Schema.Json>>) => ({
      ...body,
      origin,
      ...(identity
        ? {
            identity: {
              publicKey: identity.publicKey,
              fingerprint: identity.fingerprint,
            },
          }
        : {}),
    }),
    ...(identity ? { sign: identity } : {}),
    // Services only verifies these routes; signing others would advertise a
    // guarantee the receiver does not enforce.
    signPaths: ["/api/platform/billing/usage"],
  };

  const post = (path: string, body: Readonly<Record<string, Schema.Json>>) => {
    const effect = postBillingJson(transport, path, body);
    const provided = httpClient
      ? Effect.provideService(effect, HttpClient.HttpClient, httpClient)
      : effect;

    return provided.pipe(fetch ? Effect.provide(fetchClientLayer(fetch)) : identityEffect);
  };

  const decode = <A>(codec: Schema.Decoder<A>, value: Schema.Json | undefined) =>
    decodeBillingBody(codec, value, "The billing service returned an invalid response.");

  return {
    summary: Effect.fn("BillingOperations.summary")(() =>
      Effect.gen(function* () {
        const body = yield* post("/api/platform/billing/summary", {});

        return yield* decode(BillingSummary, body);
      }),
    ),

    portal: Effect.fn("BillingOperations.portal")(({ returnUrl }) =>
      Effect.gen(function* () {
        const body = yield* post("/api/platform/billing/portal", {
          returnUrl: returnUrl ?? null,
        });

        const decoded = yield* decode(BillingUrl, body);

        return { url: decoded.url };
      }),
    ),

    checkout: Effect.fn("BillingOperations.checkout")(({ tenantId, request }) =>
      Effect.gen(function* () {
        const body = yield* post("/api/platform/billing/checkout", {
          tenantId,
          trialDays: request.trialDays ?? null,
        });

        const decoded = yield* decode(BillingUrl, body);

        return { url: decoded.url, quantity: decoded.quantity ?? 1 };
      }),
    ),

    invoices: Effect.fn("BillingOperations.invoices")(() =>
      Effect.gen(function* () {
        const body = yield* post("/api/platform/billing/invoices", {});

        return yield* decode(BillingInvoicesResponse, body);
      }),
    ),

    reportUsage: Effect.fn("BillingOperations.reportUsage")(({ deviceCount, tenantCount }) =>
      post("/api/platform/billing/usage", { deviceCount, tenantCount }).pipe(Effect.asVoid),
    ),

    renameTenant: Effect.fn("BillingOperations.renameTenant")(() => Effect.void),

    preflightTenantDeletion: Effect.fn("BillingOperations.preflightTenantDeletion")(
      () => Effect.void,
    ),

    cancelTenant: Effect.fn("BillingOperations.cancelTenant")(() =>
      Effect.succeed("none" as const),
    ),
  };
};
