import { Effect, Schema } from "effect";
import { HttpClient } from "effect/http";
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
  /** Shared Effect transport supplied by the composition root. */
  readonly httpClient?: HttpClient.HttpClient;
};

export const makeRemoteBillingService = ({
  url,
  licenseKey,
  origin,
  identity,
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
  };

  const post = (path: string, body: Readonly<Record<string, Schema.Json>>) => {
    const effect = postBillingJson(transport, path, body);

    return httpClient ? Effect.provideService(effect, HttpClient.HttpClient, httpClient) : effect;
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
