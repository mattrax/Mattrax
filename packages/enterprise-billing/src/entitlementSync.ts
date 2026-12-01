import { Effect, identity, Layer, Option, Schema } from "effect";
import { FetchHttpClient, HttpClient, HttpClientRequest } from "effect/http";
import { HttpApiSchema } from "effect/http-api";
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
  /**
   * Permit plaintext HTTP to a loopback origin for local development. The
   * request carries the shared services token, so every other destination must
   * use HTTPS.
   */
  readonly allowInsecureHttp?: "development-only";
  /** Injected fetch seam for tests; production uses the shared HttpClient. */
  readonly fetch?: typeof globalThis.fetch;
  /** Shared Effect transport supplied by the composition root. */
  readonly httpClient?: HttpClient.HttpClient;
};

/**
 * Loopback names and addresses a development deployment can use over HTTP.
 *
 * Kept local instead of importing `@mattrax/cloud-services` (its dev mailbox is
 * not a billing dependency). Keep it in step with `isLoopbackHost` in
 * `packages/cloud-services/src/devMailbox.ts`.
 */
export const isLoopbackHostname = (hostname: string) => {
  const host = hostname.toLowerCase().replaceAll(/^\[|\]$/g, "");

  return (
    host === "localhost" ||
    host.endsWith(".localhost") ||
    host === "::1" ||
    /^127\.\d{1,3}\.\d{1,3}\.\d{1,3}$/.test(host)
  );
};

/**
 * The entitlement snapshot. The sender and the application's receiver both use
 * the domain schema, so a revision the receiver rejects is rejected here too.
 */
export type Entitlement = BillingEntitlement;

/** An entitlement push is best-effort and must not pin the caller open. */
export const ENTITLEMENT_SYNC_TIMEOUT_MS = 15_000;

/** The target URL or the shared HTTP client is not configured. */
export class EntitlementSyncMisconfigured extends Schema.TaggedError<EntitlementSyncMisconfigured>()(
  "EntitlementSyncMisconfigured",
  {
    message: Schema.String,
  },
) {}

/** The entitlement snapshot does not satisfy the shared billing contract. */
export class EntitlementSyncInvalid extends Schema.TaggedError<EntitlementSyncInvalid>()(
  "EntitlementSyncInvalid",
  {
    message: Schema.String,
  },
) {}

/** The application deployment could not be reached. */
export class EntitlementSyncUnavailable extends Schema.TaggedError<EntitlementSyncUnavailable>()(
  "EntitlementSyncUnavailable",
  {
    message: Schema.String,
  },
) {}

/** The application deployment did not answer inside the sync budget. */
export class EntitlementSyncTimeout extends Schema.TaggedError<EntitlementSyncTimeout>()(
  "EntitlementSyncTimeout",
  {
    message: Schema.String,
  },
) {}

/** The application deployment answered with a non-2xx status. */
export class EntitlementSyncRejected extends Schema.TaggedError<EntitlementSyncRejected>()(
  "EntitlementSyncRejected",
  {
    message: Schema.String,
    status: Schema.Number,
  },
) {}

export type EntitlementSyncError =
  | EntitlementSyncMisconfigured
  | EntitlementSyncInvalid
  | EntitlementSyncUnavailable
  | EntitlementSyncTimeout
  | EntitlementSyncRejected;

/**
 * The HTTP status a caller should surface for each failure. These are not
 * modelled on an endpoint here: the services runtime reports them to Stripe,
 * and the map keeps a gateway timeout distinguishable from a bad gateway or a
 * local misconfiguration when they are surfaced by an HTTP wrapper.
 */
export const EntitlementSyncErrors = [
  EntitlementSyncMisconfigured.pipe(HttpApiSchema.status(500)),
  EntitlementSyncInvalid.pipe(HttpApiSchema.status(500)),
  EntitlementSyncUnavailable.pipe(HttpApiSchema.status(502)),
  EntitlementSyncTimeout.pipe(HttpApiSchema.status(504)),
  EntitlementSyncRejected.pipe(HttpApiSchema.status(502)),
] as const;

const fetchClientLayer = (fetchImpl: typeof globalThis.fetch) =>
  FetchHttpClient.layer.pipe(Layer.provide(Layer.succeed(FetchHttpClient.Fetch, fetchImpl)));

export type EntitlementSyncTargetOptions = {
  readonly allowInsecureHttp?: "development-only";
};

/**
 * The reason `url` cannot receive the shared services token, or `null` when it
 * can. Exporting this lets the services composition roots fail at startup
 * instead of booting and then dropping every entitlement push.
 */
export const entitlementTargetProblem = (
  url: string,
  options: EntitlementSyncTargetOptions = {},
): string | null => {
  let target: URL;

  try {
    target = new URL("/api/internal/billing/entitlement", url.endsWith("/") ? url : url + "/");
  } catch {
    return "CLOUD_URL must be an http(s) URL";
  }

  if (target.protocol === "https:") return null;

  if (target.protocol !== "http:") return "CLOUD_URL must be an http(s) URL";

  if (options.allowInsecureHttp === "development-only" && isLoopbackHostname(target.hostname))
    return null;

  return "CLOUD_URL must be an https URL; plaintext HTTP is only allowed for an explicit loopback development origin.";
};

export const makeEntitlementSync =
  ({ url, token, allowInsecureHttp, fetch, httpClient }: EntitlementSyncOptions) =>
  (entitlement: Entitlement): Effect.Effect<void, EntitlementSyncError> =>
    Effect.gen(function* () {
      const problem = entitlementTargetProblem(
        url,
        allowInsecureHttp === undefined ? {} : { allowInsecureHttp },
      );

      if (problem)
        return yield* Effect.fail(new EntitlementSyncMisconfigured({ message: problem }));

      const target = new URL(
        "/api/internal/billing/entitlement",
        url.endsWith("/") ? url : url + "/",
      );

      const client =
        httpClient ?? Option.getOrUndefined(yield* Effect.serviceOption(HttpClient.HttpClient));

      if (!client)
        return yield* Effect.fail(
          new EntitlementSyncMisconfigured({
            message: "The entitlement HTTP client is not configured.",
          }),
        );

      // Validate before the round trip: a revision the receiver will reject is
      // a defect in the caller, not something to discover over HTTP.
      const payload = yield* Effect.try({
        try: () => Schema.encodeUnknownSync(BillingEntitlement)(entitlement),
        catch: () =>
          new EntitlementSyncInvalid({ message: "The billing entitlement is not valid." }),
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
        Effect.mapError(
          () =>
            new EntitlementSyncUnavailable({
              message: "The application deployment is unavailable.",
            }),
        ),
        Effect.timeoutOrElse({
          duration: ENTITLEMENT_SYNC_TIMEOUT_MS,
          orElse: () =>
            Effect.fail(
              new EntitlementSyncTimeout({
                message: `The application deployment did not answer within ${ENTITLEMENT_SYNC_TIMEOUT_MS}ms.`,
              }),
            ),
        }),
      );

      const { status, text } = yield* exchange;

      if (status < 200 || status > 299)
        return yield* Effect.fail(
          new EntitlementSyncRejected({
            message: text || "The application deployment rejected the entitlement.",
            status,
          }),
        );
    }).pipe(fetch ? Effect.provide(fetchClientLayer(fetch)) : identity);
