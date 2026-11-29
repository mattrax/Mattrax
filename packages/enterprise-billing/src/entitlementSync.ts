import { Effect, identity, Layer, Option, Schema } from "effect";
import { FetchHttpClient, HttpClient, HttpClientRequest } from "effect/http";
import { BillingEntitlement } from "@mattrax/enterprise-domain";

/**
 * Push a tenant's billing entitlement to the application deployment.
 *
 * The application keeps a tiny cached plan/status on its organisation row so
 * device and tenant limits can be enforced without calling this service on
 * every request. Billing state remains authoritative here.
 */
export type EntitlementSyncOptions = {
  /** Application origin, e.g. `https://mattrax.app`. */
  readonly url: string;
  /** Shared machine-to-machine token. */
  readonly token: string;
  /** Injected fetch seam for tests; production uses the shared HttpClient. */
  readonly fetch?: typeof globalThis.fetch;
  /** Shared Effect transport supplied by the composition root. */
  readonly httpClient?: HttpClient.HttpClient;
};

/**
 * The entitlement snapshot. The sender and the application's receiver both use
 * the domain schema, so a revision the receiver rejects is rejected here too.
 */
export type Entitlement = BillingEntitlement;

/** An entitlement push is best-effort and must not pin the caller open. */
export const ENTITLEMENT_SYNC_TIMEOUT_MS = 15_000;

const fetchClientLayer = (fetchImpl: typeof globalThis.fetch) =>
  FetchHttpClient.layer.pipe(Layer.provide(Layer.succeed(FetchHttpClient.Fetch, fetchImpl)));

export const makeEntitlementSync =
  ({ url, token, fetch, httpClient }: EntitlementSyncOptions) =>
  (entitlement: Entitlement): Effect.Effect<void, Error> =>
    Effect.gen(function* () {
      const target = new URL(
        "/api/internal/billing/entitlement",
        url.endsWith("/") ? url : url + "/",
      );

      if (target.protocol !== "https:" && target.protocol !== "http:")
        return yield* Effect.fail(new Error("CLOUD_URL must be an http(s) URL"));

      const client =
        httpClient ?? Option.getOrUndefined(yield* Effect.serviceOption(HttpClient.HttpClient));

      if (!client)
        return yield* Effect.fail(new Error("The entitlement HTTP client is not configured."));

      // Validate before the round trip: a revision the receiver will reject is
      // a defect in the caller, not something to discover over HTTP.
      const payload = yield* Effect.try({
        try: () => Schema.encodeUnknownSync(BillingEntitlement)(entitlement),
        catch: () => new Error("The billing entitlement is not valid."),
      });

      const exchange = Effect.gen(function* () {
        const response = yield* client.execute(
          HttpClientRequest.post(target.toString()).pipe(
            HttpClientRequest.bearerToken(token),
            HttpClientRequest.bodyText(JSON.stringify(payload), "application/json"),
          ),
        );

        return { status: response.status, text: yield* response.text };
      }).pipe(
        Effect.mapError(() => new Error("The application deployment is unavailable.")),
        Effect.timeoutOrElse({
          duration: ENTITLEMENT_SYNC_TIMEOUT_MS,
          orElse: () =>
            Effect.fail(
              new Error(
                `The application deployment did not answer within ${ENTITLEMENT_SYNC_TIMEOUT_MS}ms.`,
              ),
            ),
        }),
      );

      const { status, text } = yield* exchange;

      if (status < 200 || status > 299)
        return yield* Effect.fail(
          new Error(text || "The application deployment rejected the entitlement."),
        );
    }).pipe(fetch ? Effect.provide(fetchClientLayer(fetch)) : identity);
