import { Effect, identity, Layer, Schema } from "effect";
import { FetchHttpClient, HttpClient } from "effect/http";
import { BillingInvoicesResponse, BillingSummary } from "@mattrax/enterprise-domain";
import type { BillingOrganization } from "@mattrax/enterprise-domain";
import type { BillingOperations, BillingUsage } from "./billingService.ts";
import type { BillingTransport } from "./billingHttp.ts";
import { BillingUrl, billingFailure, decodeBillingBody, postBillingJson } from "./billingHttp.ts";

/**
 * A usage report the hosted receiver accepts: it must name the tenant the
 * budget belongs to. The licence path keeps the organization optional because
 * the licence server scopes the call by credential.
 */
export type HostedBillingUsageReport = BillingUsage & { readonly organizationId: string };

/**
 * Hosted tenant billing through the services deployment.
 *
 * Cloud sends the tenant identity and a usage snapshot; services owns the
 * Stripe account, the customer mapping and the subscription rows. The Cloud
 * deployment never needs a Stripe secret.
 */

export type ServicesBillingOptions = {
  /** Services origin, e.g. `https://services.mattrax.app`. */
  readonly url: string;
  /** Cloud-to-services bearer token. */
  readonly token: string;
  /** Public origin of this deployment, used for Stripe return URLs. */
  readonly origin: string;
  /** Injected fetch seam for tests; production uses the shared HttpClient. */
  readonly fetch?: typeof globalThis.fetch;
  /** Shared Effect transport supplied by the composition root. */
  readonly httpClient?: HttpClient.HttpClient;
};

const Reclamation = Schema.Literals(["cancelled", "at_period_end", "none"]);

const fetchClientLayer = (fetchImpl: typeof globalThis.fetch) =>
  FetchHttpClient.layer.pipe(Layer.provide(Layer.succeed(FetchHttpClient.Fetch, fetchImpl)));

export const makeServicesBillingService = ({
  url,
  token,
  origin,
  fetch,
  httpClient,
}: ServicesBillingOptions): BillingOperations => {
  const transport: BillingTransport = {
    baseUrl: url,
    token,
    invalidUrl: "MATTRAX_SERVICES_URL must be an https: URL",
    unavailable: "The services deployment is unavailable. Try again shortly.",
    rejected: "The services deployment rejected the request.",
    target: "The services deployment",
  };

  const post = (path: string, body: Readonly<Record<string, Schema.Json>>) => {
    const effect = postBillingJson(transport, path, body);
    const provided = httpClient
      ? Effect.provideService(effect, HttpClient.HttpClient, httpClient)
      : effect;

    return provided.pipe(fetch ? Effect.provide(fetchClientLayer(fetch)) : identity);
  };

  const decode = <A>(codec: Schema.Decoder<A>, value: Schema.Json | undefined) =>
    decodeBillingBody(codec, value, "The services deployment returned an invalid response.");

  /** Send the projection the contract names, not the caller's wider row. */
  const organizationBody = (organization: BillingOrganization): BillingOrganization => ({
    id: organization.id,
    name: organization.name,
  });

  /**
   * Report both device counts even when the caller omitted the derived one;
   * the services side uses it for limit messaging.
   */
  const withDeviceCounts = <A extends BillingUsage>(usage: A) => ({
    ...usage,
    devicesUsed: usage.devicesUsed ?? usage.deviceCount,
  });

  /**
   * The hosted usage route requires a tenant. Reject a report without one here
   * rather than posting a body the receiver will always answer with a 400.
   */
  const hostedUsageReport = (usage: BillingUsage) =>
    usage.organizationId == null
      ? Effect.fail(billingFailure("A usage report must name an organization."))
      : Effect.succeed<HostedBillingUsageReport>({
          ...withDeviceCounts(usage),
          organizationId: usage.organizationId,
        });

  return {
    summary: Effect.fn("BillingOperations.summary")(
      ({ organizationId, accountId, organization, usage }) =>
        Effect.gen(function* () {
          const body = yield* post("/v1/billing/hosted/summary", {
            organizationId,
            accountId,
            organization: organizationBody(organization),
            usage: withDeviceCounts(usage),
          });

          return yield* decode(BillingSummary, body);
        }),
    ),

    portal: Effect.fn("BillingOperations.portal")(({ tenantId, organization, returnUrl }) =>
      Effect.gen(function* () {
        const body = yield* post("/v1/billing/hosted/portal", {
          origin,
          tenantId,
          organization: organizationBody(organization),
          returnUrl: returnUrl ?? null,
        });

        const decoded = yield* decode(BillingUrl, body);

        return { url: decoded.url };
      }),
    ),

    checkout: Effect.fn("BillingOperations.checkout")(
      ({ tenantId, organization, request, usage }) =>
        Effect.gen(function* () {
          const body = yield* post("/v1/billing/hosted/checkout", {
            origin,
            tenantId,
            organization: organizationBody(organization),
            usage: withDeviceCounts(usage),
            request: { trialDays: request.trialDays ?? null },
          });

          const decoded = yield* decode(BillingUrl, body);

          return { url: decoded.url, quantity: decoded.quantity ?? 1 };
        }),
    ),

    invoices: Effect.fn("BillingOperations.invoices")(({ organization }) =>
      Effect.gen(function* () {
        const body = yield* post("/v1/billing/hosted/invoices", {
          organization: organizationBody(organization),
        });

        return yield* decode(BillingInvoicesResponse, body);
      }),
    ),

    reportUsage: Effect.fn("BillingOperations.reportUsage")((usage) =>
      Effect.flatMap(hostedUsageReport(usage), (report) =>
        post("/v1/billing/hosted/usage", report).pipe(Effect.asVoid),
      ),
    ),

    renameTenant: Effect.fn("BillingOperations.renameTenant")(({ tenantId, name }) =>
      post("/v1/billing/hosted/rename", { tenantId, name }).pipe(Effect.asVoid),
    ),

    preflightTenantDeletion: Effect.fn("BillingOperations.preflightTenantDeletion")(
      ({ tenantId }) =>
        post("/v1/billing/hosted/teardown/preflight", { tenantId }).pipe(Effect.asVoid),
    ),

    cancelTenant: Effect.fn("BillingOperations.cancelTenant")(({ tenantId }) =>
      Effect.gen(function* () {
        const body = yield* post("/v1/billing/hosted/teardown", { tenantId });

        return yield* decode(Reclamation, body);
      }),
    ),
  };
};
