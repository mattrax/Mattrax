import { Effect, Option, Schema } from "effect";
import { HttpClient, HttpClientRequest } from "effect/http";
import { deploymentRequestHeaders } from "@mattrax/crypto";
import type { DeploymentRequestSigner } from "./deploymentIdentity.ts";
import { EnterpriseNotConfigured, EnterpriseStripeError } from "@mattrax/enterprise-domain";

/**
 * Shared HTTP plumbing for the two billing clients.
 *
 * The application deployment reaches billing two ways: a self-hosted deployment
 * forwards licence operations to the cloud deployment, and the cloud deployment
 * forwards hosted tenant operations to the services deployment. Both speak the
 * same JSON-over-POST protocol, so the endpoint, error and decode handling lives
 * here once.
 */

/** Licence and hosted billing calls are routine and must fail fast. */
export const BILLING_REQUEST_TIMEOUT_MS = 15_000;

/** A Stripe-hosted redirect. `quantity` is present on a checkout reply. */
export const BillingUrl = Schema.Struct({
  url: Schema.String,
  quantity: Schema.optional(Schema.Number),
});

export type BillingUrl = typeof BillingUrl.Type;

/** The error body both deployments return alongside a failure status. */
export const BillingErrorBody = Schema.Struct({ message: Schema.optional(Schema.String) });

export const billingFailure = (message: string) => new EnterpriseStripeError({ message });

export const billingEndpoint = (base: string, path: string, invalidUrl: string) => {
  const url = new URL(path, base.endsWith("/") ? base : `${base}/`);

  if (url.protocol !== "https:") throw new Error(invalidUrl);

  return url.toString();
};

export const safeJson = (text: string): Schema.Json | undefined => {
  try {
    return Option.getOrUndefined(Schema.decodeUnknownOption(Schema.Json)(JSON.parse(text)));
  } catch {
    return undefined;
  }
};

/** Decode a successful reply, mapping a malformed body to a typed failure. */
export const decodeBillingBody = <A>(
  codec: Schema.Decoder<A>,
  value: Schema.Json | undefined,
  invalidResponse: string,
): Effect.Effect<A, EnterpriseStripeError> =>
  Option.match(Schema.decodeUnknownOption(codec)(value), {
    onNone: () => Effect.fail(billingFailure(invalidResponse)),
    onSome: (decoded) => Effect.succeed(decoded),
  });

export type BillingTransport = {
  /** Deployment origin, for example `https://services.mattrax.app`. */
  readonly baseUrl: string;
  /** Bearer credential; sent only in the Authorization header. */
  readonly token: string;
  /** Message for a base URL that is not an https: URL. */
  readonly invalidUrl: string;
  /** Message for a transport failure or a deadline. */
  readonly unavailable: string;
  /** Fallback message when a failure body is not JSON. */
  readonly rejected: string;
  /** Subject of the deadline copy, for example `The services deployment`. */
  readonly target: string;
  /** Whether a 503 means this deployment has no billing configuration. */
  readonly notConfiguredOn503?: boolean;
  /** Per-deployment request body wrapper (the licence client adds its origin). */
  readonly wrap?: (
    body: Readonly<Record<string, Schema.Json>>,
  ) => Readonly<Record<string, Schema.Json>>;
  /**
   * Optional Ed25519 deployment signer. Older services ignore the headers; a
   * deployment that has not registered a key simply omits them.
   */
  readonly sign?: DeploymentRequestSigner;
  /** Paths services actually verifies. Omit to sign every request. */
  readonly signPaths?: ReadonlyArray<string>;
};

/**
 * One authenticated JSON exchange. The deadline covers the response body as
 * well as the headers, and a non-2xx reply becomes the deployment's typed
 * failure rather than a transport error.
 */
export const postBillingJson = (
  transport: BillingTransport,
  path: string,
  body: Readonly<Record<string, Schema.Json>>,
): Effect.Effect<Schema.Json | undefined, EnterpriseStripeError | EnterpriseNotConfigured> =>
  Effect.gen(function* () {
    const target = yield* Effect.try({
      try: () => billingEndpoint(transport.baseUrl, path, transport.invalidUrl),
      catch: (cause) =>
        billingFailure(cause instanceof Error ? cause.message : "Invalid billing URL"),
    });

    const client = Option.getOrUndefined(yield* Effect.serviceOption(HttpClient.HttpClient));

    if (!client)
      return yield* Effect.fail(billingFailure("The billing HTTP client is not configured."));

    const payload = transport.wrap ? transport.wrap(body) : body;
    const payloadText = JSON.stringify(payload);
    const signer = transport.sign;
    const shouldSign =
      signer !== undefined &&
      (transport.signPaths === undefined || transport.signPaths.includes(path));
    const signature =
      shouldSign && signer
        ? Option.getOrUndefined(
            yield* Effect.option(
              signer.signRequest({
                method: "POST",
                path: new URL(target).pathname,
                body: payloadText,
              }),
            ),
          )
        : undefined;

    const exchange = Effect.gen(function* () {
      let request = HttpClientRequest.post(target).pipe(
        HttpClientRequest.bearerToken(transport.token),
        HttpClientRequest.acceptJson,
        HttpClientRequest.bodyText(payloadText, "application/json"),
      );

      if (signature && transport.sign)
        request = HttpClientRequest.setHeaders(
          request,
          deploymentRequestHeaders(
            transport.sign.fingerprint,
            signature.timestamp,
            signature.signature,
          ),
        );

      const response = yield* client.execute(request);

      return { status: response.status, text: yield* response.text };
    }).pipe(
      Effect.mapError(() => billingFailure(transport.unavailable)),
      Effect.timeoutOrElse({
        duration: BILLING_REQUEST_TIMEOUT_MS,
        orElse: () =>
          Effect.fail(
            billingFailure(
              `${transport.target} did not answer within ${BILLING_REQUEST_TIMEOUT_MS}ms.`,
            ),
          ),
      }),
    );

    const { status, text } = yield* exchange;

    if (status < 200 || status > 299) {
      const parsed = Option.getOrUndefined(
        Schema.decodeUnknownOption(BillingErrorBody)(safeJson(text)),
      );
      const message = parsed?.message ?? transport.rejected;

      return yield* Effect.fail(
        status === 503 && transport.notConfiguredOn503
          ? new EnterpriseNotConfigured({ message })
          : billingFailure(message),
      );
    }

    return safeJson(text);
  });
