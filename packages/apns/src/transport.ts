import { Data, Effect, identity, Layer, Option, Schema } from "effect";
import { FetchHttpClient, HttpClient, HttpClientRequest } from "effect/http";

export class ApnsError extends Data.TaggedError("ApnsError")<{
  message: string;
  cause?: unknown;
  /** Failure mode so callers can distinguish transport, timeout and rejection. */
  reason?: "certificate" | "connect" | "request" | "timeout" | "rejected";
}> {}

export const APNS_PRODUCTION_ENDPOINT = "https://api.push.apple.com";

/** Apple's gateway is fast or the token is dead; never hold a push open. */
export const APNS_REQUEST_TIMEOUT_MS = 10_000;

/** The relay is our own service, so the same deadline applies. */
export const APNS_RELAY_TIMEOUT_MS = 10_000;

export const ApnsPushRequest = Schema.Struct({
  /** Hex encoded device push token. */
  pushToken: Schema.String,
  pushMagic: Schema.String,
  topic: Schema.String,
  /** PEM certificate. Required by transports that attach it directly. */
  certPem: Schema.optional(Schema.String),
  /** PEM private key. Required by transports that attach it directly. */
  privateKeyPem: Schema.optional(Schema.String),
});

export type ApnsPushRequest = typeof ApnsPushRequest.Type;

/**
 * A relay request always carries the tenant's certificate and key: the relay
 * has no other credential to sign the push with. The direct transports accept
 * the same fields as optional defaults instead.
 */
export const ApnsRelayPushRequest = Schema.Struct({
  ...ApnsPushRequest.fields,
  certPem: Schema.String,
  privateKeyPem: Schema.String,
});

export type ApnsRelayPushRequest = typeof ApnsRelayPushRequest.Type;

/**
 * The relay client may omit the certificate fields when the transport has
 * defaults, so its wire body keeps the same shape with optional credentials.
 * The relay itself upgrades this to {@link ApnsRelayPushRequest}.
 */
const ApnsRelayPushBody = Schema.Struct({
  ...ApnsRelayPushRequest.fields,
  certPem: Schema.optional(Schema.String),
  privateKeyPem: Schema.optional(Schema.String),
});

export type ApnsPushTransport = {
  readonly name: string;
  /** Whether this deployment can actually deliver pushes. */
  readonly available: boolean;
  readonly push: (request: ApnsPushRequest) => Effect.Effect<void, ApnsError>;
};

export const apnsHeaders = (topic: string) => ({
  "apns-topic": topic,
  "apns-push-type": "mdm",
  "apns-priority": "10",
  "content-type": "application/json",
});

export const apnsBody = (pushMagic: string) => JSON.stringify({ mdm: pushMagic });

/** The exact HTTP request Apple expects for an MDM wake-up push. */
export const buildApnsRequest = (
  request: Pick<ApnsPushRequest, "pushToken" | "pushMagic" | "topic">,
  endpoint = APNS_PRODUCTION_ENDPOINT,
) => ({
  url: `${endpoint}/3/device/${request.pushToken}`,
  method: "POST" as const,
  headers: apnsHeaders(request.topic),
  body: apnsBody(request.pushMagic),
});

/** An `HttpClient` over a specific fetch implementation (binding or stub). */
const fetchClientLayer = (fetchImpl: typeof globalThis.fetch) =>
  FetchHttpClient.layer.pipe(Layer.provide(Layer.succeed(FetchHttpClient.Fetch, fetchImpl)));

const rejected = (status: number, text: string) =>
  `APNs rejected push (HTTP ${status})${text ? `: ${text}` : ""}`;

/**
 * Deliver through a preconfigured Workers mTLS Fetcher binding. Whitelabel
 * deployments deploy one binding per APNs certificate.
 */
export function MtlsPushTransport(options: {
  fetch: (request: Request) => Promise<Response>;
  readonly timeoutMs?: number;
}): ApnsPushTransport {
  const timeoutMs = options.timeoutMs ?? APNS_REQUEST_TIMEOUT_MS;
  const fetchImpl: typeof globalThis.fetch = (input, init) =>
    options.fetch(new Request(input, init));

  return {
    name: "mtls",
    available: true,
    push: (input) => {
      const request = buildApnsRequest(input);

      return Effect.gen(function* () {
        const client = yield* HttpClient.HttpClient;

        // The deadline covers the response body as well as the headers, so a
        // stalled APNs reply fails like a hung connect.
        const exchange = Effect.gen(function* () {
          const response = yield* client.execute(
            HttpClientRequest.post(request.url).pipe(
              HttpClientRequest.setHeaders(request.headers),
              HttpClientRequest.bodyText(request.body, "application/json"),
            ),
          );

          return {
            status: response.status,
            text: yield* response.text.pipe(Effect.orElseSucceed(() => "")),
          };
        }).pipe(
          Effect.mapError((cause) => new ApnsError({ message: "APNs mTLS request failed", cause })),
          Effect.timeoutOrElse({
            duration: timeoutMs,
            orElse: () =>
              Effect.fail(
                new ApnsError({ message: `APNs request timed out after ${timeoutMs}ms` }),
              ),
          }),
        );

        const { status, text } = yield* exchange;

        if (status !== 200)
          return yield* Effect.fail(new ApnsError({ message: rejected(status, text) }));
      }).pipe(Effect.provide(fetchClientLayer(fetchImpl)));
    },
  };
}

const bytesToHex = (bytes: Uint8Array) =>
  Array.from(bytes, (byte) => byte.toString(16).padStart(2, "0")).join("");

/**
 * HMAC signature for relay requests: `hex(HMAC-SHA256(secret, timestamp.body))`.
 * Exported so the relay and its tests can verify requests independently.
 */
export async function relaySignature(
  secret: string,
  timestamp: string,
  body: string,
): Promise<string> {
  const key = await crypto.subtle.importKey(
    "raw",
    new TextEncoder().encode(secret),
    { name: "HMAC", hash: "SHA-256" },
    false,
    ["sign"],
  );

  const signature = await crypto.subtle.sign(
    "HMAC",
    key,
    new TextEncoder().encode(`${timestamp}.${body}`),
  );

  return bytesToHex(new Uint8Array(signature));
}

export type RelayPushTransportOptions = {
  readonly url: string;
  /** Shared HMAC secret. Use \`token\` for a per-deployment licence instead. */
  readonly secret?: string;
  /** Bearer token (a deployment licence key) for relays that validate it. */
  readonly token?: string;
  /** Override for tests or alternative runtimes. */
  readonly fetch?: typeof globalThis.fetch;
  /** Shared Effect transport supplied by the composition root. */
  readonly httpClient?: HttpClient.HttpClient;
  /** Override for deterministic signatures in tests. */
  readonly now?: () => number;
  /** Deadline for the relay request. Defaults to {@link APNS_RELAY_TIMEOUT_MS}. */
  readonly timeoutMs?: number;
};

/**
 * HMAC-signed HTTP delivery to a push relay. Hosted Cloud uses this because a
 * single Worker cannot attach a different client certificate per tenant.
 */
export function RelayPushTransport(options: RelayPushTransportOptions): ApnsPushTransport {
  const doFetch = options.fetch ?? globalThis.fetch.bind(globalThis);
  const now = options.now ?? (() => Math.floor(Date.now() / 1000));
  const timeoutMs = options.timeoutMs ?? APNS_RELAY_TIMEOUT_MS;

  return {
    name: "relay",
    available: Boolean(options.secret || options.token),
    push: (input) =>
      Effect.gen(function* () {
        const body = JSON.stringify(Schema.encodeSync(ApnsRelayPushBody)(input));

        const headers: Record<string, string> = {};

        if (options.secret) {
          const timestamp = String(now());
          headers["x-apns-timestamp"] = timestamp;
          headers["x-apns-signature"] = yield* Effect.tryPromise({
            try: () => relaySignature(options.secret!, timestamp, body),
            catch: (cause) => new ApnsError({ message: "APNs relay signing failed", cause }),
          });
        }

        if (options.token) headers.authorization = `Bearer ${options.token}`;

        const client =
          options.httpClient ??
          Option.getOrUndefined(yield* Effect.serviceOption(HttpClient.HttpClient));

        if (!client)
          return yield* Effect.fail(
            new ApnsError({ message: "The APNs relay HTTP client is not configured" }),
          );

        // The relay talks to APNs on our behalf; a hung relay must not hold
        // the Worker's request open, and the deadline covers the body read too.
        const exchange = Effect.gen(function* () {
          const response = yield* client.execute(
            HttpClientRequest.post(options.url).pipe(
              HttpClientRequest.setHeaders(headers),
              HttpClientRequest.bodyText(body, "application/json"),
            ),
          );

          return {
            status: response.status,
            text: yield* response.text.pipe(Effect.orElseSucceed(() => "")),
          };
        }).pipe(
          Effect.mapError(
            (cause) => new ApnsError({ message: "APNs relay request failed", cause }),
          ),
          Effect.timeoutOrElse({
            duration: timeoutMs,
            orElse: () =>
              Effect.fail(
                new ApnsError({ message: `APNs relay request timed out after ${timeoutMs}ms` }),
              ),
          }),
        );

        const { status, text } = yield* exchange;

        if (status < 200 || status > 299)
          return yield* Effect.fail(new ApnsError({ message: rejected(status, text) }));
      }).pipe(options.fetch ? Effect.provide(fetchClientLayer(doFetch)) : identity),
  };
}

/** Fallback used when no transport is configured (Cloud without a relay). */
export function NoopPushTransport(
  reason = "No APNs push transport is configured",
): ApnsPushTransport {
  return {
    name: "noop",
    available: false,
    push: () => Effect.fail(new ApnsError({ message: reason })),
  };
}
