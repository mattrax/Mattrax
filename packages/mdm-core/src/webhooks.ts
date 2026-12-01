import {
  Crypto,
  WebhookDeliveryId,
  WebhookEventId,
  constantTimeEqual,
  hmacSha256Hex,
} from "@mattrax/crypto";
import {
  Cause,
  Context,
  Data,
  Duration,
  Effect,
  Layer,
  Option,
  Result,
  Schedule,
  Schema,
} from "effect";
import { FetchHttpClient, HttpClient, HttpClientError, HttpClientRequest } from "effect/http";
import { and, asc, eq, gte, lt } from "drizzle-orm";
import type { Db } from "@mattrax/enterprise-core";
import { schema as s } from "@mattrax/enterprise-core";
import {
  WEBHOOK_DELIVERY_HEADER,
  WEBHOOK_EVENT_HEADER,
  WEBHOOK_SIGNATURE_HEADER,
  WEBHOOK_SIGNATURE_TOLERANCE_SECONDS,
  WEBHOOK_TEST_EVENT,
  WEBHOOK_TIMESTAMP_HEADER,
  parseWebhookSignatureHeader,
  webhookSignatureMessage,
  webhookUrlProblem,
} from "@mattrax/enterprise-domain";
import type { WebhookDeliveryStatus, WebhookEventType } from "@mattrax/enterprise-domain";
import { WebhookDestinationPolicy } from "./webhookDestination.js";
import type { WebhookDestinationPolicyService } from "./webhookDestination.js";

/**
 * Signature, delivery and retry helpers for customer webhooks.
 *
 * Delivery is best-effort by design: a customer endpoint can be slow, broken
 * or hostile, and must never fail the device action that produced the event.
 * Every outbound request has a deadline, retries back off exponentially with
 * jitter, and every database write is isolated.
 */

export type WebhookEndpointRow = typeof s.webhookEndpoint.$inferSelect;

export type WebhookEventInput = {
  readonly organizationId: string;
  readonly type: WebhookEventType | typeof WEBHOOK_TEST_EVENT;
  /** Target type/id plus small, secret-free context copied from the audit row. */
  readonly data?: Schema.JsonObject;
  readonly id?: string;
  readonly occurredAt?: Date;
};

export const WebhookPayload = Schema.Struct({
  id: Schema.String,
  type: Schema.String,
  occurredAt: Schema.String,
  organizationId: Schema.String,
  data: Schema.JsonObject,
});

export type WebhookPayload = typeof WebhookPayload.Type;

export type WebhookDeliveryOptions = {
  /** Application secret used to unseal endpoint signing secrets. */
  readonly authSecret?: string;
  /**
   * Resolved-address policy for the destination hostname. Hosts assemble one
   * so every path (create, test, delivery, retry) shares the same resolver and
   * TTL cache. Omitted callers fall back to the process policy.
   */
  readonly destination?: WebhookDestinationPolicyService;
  readonly now?: Date;
};

export type WebhookDeliveryOutcome = {
  readonly status: WebhookDeliveryStatus;
  readonly responseStatus: number | null;
  readonly error: string | null;
  readonly durationMs: number;
};

const DEFAULT_TIMEOUT_MS = 5_000;

const DEFAULT_CONCURRENCY = 4;

const MAX_ERROR_LENGTH = 500;

const RETENTION_DAYS = 30;

const MAX_ATTEMPTS = 3;

/** Attempt-0 delivery rows written per multi-row insert. */
const ENQUEUE_BATCH_SIZE = 100;

/** Split values into fixed-size chunks for bounded multi-row statements. */
const chunk = <T>(values: ReadonlyArray<T>, size: number): T[][] => {
  const chunks: T[][] = [];

  for (let index = 0; index < values.length; index += size)
    chunks.push(values.slice(index, index + size));

  return chunks;
};

/** First retry delay; each later attempt doubles it, with jitter. */
const DEFAULT_RETRY_BASE_DELAY_MS = 250;

/**
 * Delivery tuning resolved from the composition root. The defaults preserve
 * the historical single-attempt, five-second, four-endpoint behaviour; hosts
 * and tests override only the fields they care about.
 */
export type WebhookDeliveryConfigService = {
  /** Per-attempt deadline covering response headers and body. */
  readonly timeoutMs: number;
  /** Outbound endpoint fan-out for one event or retry pass. */
  readonly concurrency: number;
  /**
   * Database fan-out while persisting attempt-0 delivery rows. Kept separate
   * from outbound concurrency so queue writes are not coupled to network
   * policy.
   */
  readonly enqueueConcurrency: number;
  /**
   * Delivery attempts made in-request, including the first. Later attempts
   * wait on an exponential, jittered backoff.
   */
  readonly attempts: number;
  /**
   * Base delay for the retry backoff. The first retry waits between 0.8x and
   * 1.2x this value, then each further retry doubles.
   */
  readonly retryBaseDelayMs: number;
};

/**
 * Deadlines and fan-out are deployment policy, not per-delivery input. A
 * reference keeps the defaults available to every caller while letting a host
 * replace the whole value once at its composition root.
 */
export const WebhookDeliveryConfig = Context.Reference<WebhookDeliveryConfigService>(
  "@mattrax/mdm-core/WebhookDeliveryConfig",
  {
    defaultValue: () => ({
      timeoutMs: DEFAULT_TIMEOUT_MS,
      concurrency: DEFAULT_CONCURRENCY,
      enqueueConcurrency: DEFAULT_CONCURRENCY,
      attempts: 1,
      retryBaseDelayMs: DEFAULT_RETRY_BASE_DELAY_MS,
    }),
  },
);

/** Resolve a complete config, overriding only the fields a caller sets. */
export const webhookDeliveryConfig = (
  overrides: Partial<WebhookDeliveryConfigService> = {},
): WebhookDeliveryConfigService => {
  const defaults = WebhookDeliveryConfig.defaultValue();

  return {
    timeoutMs: overrides.timeoutMs ?? defaults.timeoutMs,
    concurrency: overrides.concurrency ?? defaults.concurrency,
    enqueueConcurrency: overrides.enqueueConcurrency ?? defaults.enqueueConcurrency,
    attempts: overrides.attempts ?? defaults.attempts,
    retryBaseDelayMs: overrides.retryBaseDelayMs ?? defaults.retryBaseDelayMs,
  };
};

/** The SSRF guard applied to every outbound delivery. */
export type WebhookUrlPolicyService = {
  /** Return a human-readable reason, or null when the URL is deliverable. */
  readonly problem: (url: string) => string | null;
};

/**
 * Connection policy for outbound delivery. The default is the production SSRF
 * guard; tests that need a local mock server import the test layer from
 * `@mattrax/mdm-core/testing` instead of a production-visible flag.
 */
export const WebhookUrlPolicy = Context.Reference<WebhookUrlPolicyService>(
  "@mattrax/mdm-core/WebhookUrlPolicy",
  { defaultValue: () => ({ problem: webhookUrlProblem }) },
);

/** The production policy: reject loopback, private and malformed URLs. */
export const WebhookUrlPolicyLive = Layer.succeed(WebhookUrlPolicy, {
  problem: webhookUrlProblem,
});

const newEventId = () => WebhookEventId.make();

const truncate = (value: string, max = MAX_ERROR_LENGTH) =>
  value.length <= max ? value : `${value.slice(0, max - 1)}…`;

const errorText = (cause: unknown): string => {
  if (cause instanceof Error) {
    const name = cause.name;
    const message = cause.message?.trim();

    if (message) return truncate(`${name}: ${message}`);

    return truncate(name || "Delivery failed");
  }

  const text = Schema.is(Schema.String)(cause) ? cause.trim() : "";

  return truncate(text || "Delivery failed");
};

/** Recover expected failures and defects, but never consume interruption. */
const recoverBestEffort =
  <A>(onFailure: (cause: unknown) => Effect.Effect<A>) =>
  <E, R>(effect: Effect.Effect<A, E, R>): Effect.Effect<A, never, R> =>
    effect.pipe(
      Effect.catchCauseIf((cause) => !Cause.hasInterrupts(cause), onFailure),
    ) as Effect.Effect<A, never, R>;

/**
 * The transport cause is what an operator can act on ("connection refused"), so
 * unwrap Effect's wrapper rather than recording its generic message.
 */
const deliveryErrorText = (cause: unknown): string => {
  if (HttpClientError.isHttpClientError(cause)) {
    const reason = cause.reason;

    if ("cause" in reason && reason.cause !== undefined) return errorText(reason.cause);
  }

  return errorText(cause);
};

/** Generate a new `whsec_` signing secret (base64url, 32 random bytes). */
export const generateWebhookSecret = (): string => {
  const bytes = crypto.getRandomValues(new Uint8Array(32));
  let binary = "";

  for (const byte of bytes) binary += String.fromCharCode(byte);

  return `whsec_${btoa(binary).replaceAll("+", "-").replaceAll("/", "_").replace(/=+$/, "")}`;
};

export const webhookSecretPrefix = (secret: string): string => secret.slice(-4);

/** HMAC-SHA256 over `<unix-seconds>.<raw-json-body>`, returned as hex. */
export const signWebhookDelivery = async (
  secret: string,
  timestamp: number,
  body: string,
): Promise<string> => hmacSha256Hex(secret, webhookSignatureMessage(timestamp, body));

/**
 * Verify a customer delivery. Returns false for malformed headers, an
 * out-of-tolerance timestamp, or a signature mismatch. Comparisons are
 * constant-time.
 */
export const verifyWebhookSignature = async (input: {
  readonly secret: string;
  readonly body: string;
  readonly signatureHeader: string;
  /** Current unix-seconds; injectable for tests. */
  readonly nowSeconds?: number;
  readonly toleranceSeconds?: number;
}): Promise<boolean> => {
  const parsed = parseWebhookSignatureHeader(input.signatureHeader);

  if (parsed.timestamp === null || parsed.signatures.length === 0) return false;
  const now = input.nowSeconds ?? Math.floor(Date.now() / 1000);
  const tolerance = input.toleranceSeconds ?? WEBHOOK_SIGNATURE_TOLERANCE_SECONDS;

  if (Math.abs(now - parsed.timestamp) > tolerance) return false;
  const expected = await signWebhookDelivery(input.secret, parsed.timestamp, input.body);

  return parsed.signatures.some((signature) => constantTimeEqual(signature, expected));
};

export const buildWebhookPayload = (
  event: WebhookEventInput,
  now = new Date(),
): WebhookPayload => ({
  id: event.id ?? newEventId(),
  type: event.type,
  occurredAt: (event.occurredAt ?? now).toISOString(),
  organizationId: event.organizationId,
  data: event.data ?? {},
});

const eventMatchesFilters = (endpoint: WebhookEndpointRow, type: string): boolean => {
  // A test delivery is explicit and ignores filters.
  if (type === WEBHOOK_TEST_EVENT) return true;
  const filters = endpoint.eventFilters;

  if (!Array.isArray(filters) || filters.length === 0) return true;

  return filters.includes(type);
};

const endpointSummary = (endpoint: WebhookEndpointRow) => ({
  id: endpoint.id,
  url: endpoint.url,
  description: endpoint.description ?? null,
  events: Array.isArray(endpoint.eventFilters) ? endpoint.eventFilters : [],
  enabled: endpoint.enabled,
  secretPrefix: endpoint.secretPrefix ?? null,
  lastDeliveryAt: endpoint.lastDeliveryAt ? new Date(endpoint.lastDeliveryAt).toISOString() : null,
  lastDeliveryStatus: endpoint.lastDeliveryStatus ?? null,
  consecutiveFailures: endpoint.consecutiveFailures ?? 0,
  createdAt: new Date(endpoint.createdAt).toISOString(),
  updatedAt: new Date(endpoint.updatedAt).toISOString(),
});

export const toWebhookEndpointInfo = endpointSummary;

/** A URL is only deliverable when the configured connection policy accepts it. */
const deliveryUrlProblem = (endpoint: WebhookEndpointRow, policy: WebhookUrlPolicyService) =>
  policy.problem(endpoint.url);

/**
 * A delivery attempt did not succeed. The dispatcher records the outcome; the
 * typed error is what makes the attempt retryable.
 */
export class WebhookDeliveryError extends Data.TaggedError("WebhookDeliveryError")<{
  readonly message: string;
  readonly responseStatus: number | null;
  /** False for permanent failures (bad URL, unreadable secret, 4xx). */
  readonly retryable: boolean;
}> {}

/**
 * Bounded exponential backoff with jitter: the first retry waits 0.8x-1.2x the
 * base delay and each later retry doubles it. A flapping endpoint therefore
 * never sees a burst of back-to-back attempts.
 */
export const webhookRetrySchedule = (
  attempts: number,
  baseDelayMs = DEFAULT_RETRY_BASE_DELAY_MS,
): Schedule.Schedule<Duration.Duration> =>
  Schedule.exponential(baseDelayMs).pipe(
    Schedule.jittered,
    Schedule.upTo({ times: Math.max(0, Math.floor(attempts) - 1) }),
  );

/** Statuses a later attempt could turn into a success. Redirects are final. */
const retryableResponseStatus = (status: number): boolean =>
  status === 408 || status === 425 || status === 429 || status >= 500;

const postWebhook = (input: {
  readonly url: string;
  readonly secret: string;
  readonly payload: WebhookPayload;
}): Effect.Effect<
  { responseStatus: number; body: string },
  WebhookDeliveryError,
  HttpClient.HttpClient
> =>
  Effect.gen(function* () {
    const body = JSON.stringify(input.payload);
    const timestamp = Math.floor(Date.now() / 1000);
    const { timeoutMs } = yield* WebhookDeliveryConfig;

    const signature = yield* Crypto.hmacSha256Hex(
      input.secret,
      webhookSignatureMessage(timestamp, body),
    ).pipe(
      Effect.mapError(
        (cause) =>
          new WebhookDeliveryError({
            message: errorText(cause),
            responseStatus: null,
            retryable: false,
          }),
      ),
    );

    const client = yield* HttpClient.HttpClient;

    // The deadline covers the response body as well as the headers, so a
    // customer endpoint that stalls mid-response still fails as a delivery
    // instead of holding the Worker request open.
    const exchange = Effect.gen(function* () {
      const response = yield* client.execute(
        HttpClientRequest.post(input.url).pipe(
          HttpClientRequest.setHeaders({
            "user-agent": "Mattrax-Webhooks/1",
            [WEBHOOK_EVENT_HEADER]: input.payload.type,
            [WEBHOOK_DELIVERY_HEADER]: input.payload.id,
            [WEBHOOK_TIMESTAMP_HEADER]: String(timestamp),
            [WEBHOOK_SIGNATURE_HEADER]: `t=${timestamp},v1=${signature}`,
          }),
          HttpClientRequest.bodyText(body, "application/json"),
        ),
      );

      // Drain the body so the connection is released; the response text is never
      // stored because it may contain customer data.
      return {
        responseStatus: response.status,
        body: yield* response.text.pipe(Effect.orElseSucceed(() => "")),
      };
    }).pipe(
      Effect.mapError(
        (cause) =>
          new WebhookDeliveryError({
            message: deliveryErrorText(cause),
            responseStatus: null,
            // Transport failures (refused, reset, DNS) are usually transient.
            retryable: true,
          }),
      ),
      Effect.timeoutOrElse({
        duration: timeoutMs,
        orElse: () =>
          Effect.fail(
            new WebhookDeliveryError({
              message: `Webhook delivery timed out after ${timeoutMs}ms`,
              responseStatus: null,
              retryable: true,
            }),
          ),
      }),
    );

    return yield* exchange;
  }).pipe(
    // Never follow a redirect: a public URL could redirect to an internal
    // address that the static guard cannot see. A 3xx is then recorded as a
    // failed delivery.
    Effect.provideService(FetchHttpClient.RequestInit, { redirect: "manual" }),
  );

type DeliveryAttemptInput = {
  readonly endpoint: WebhookEndpointRow;
  readonly payload: WebhookPayload;
  readonly authSecret: string;
  readonly destination?: WebhookDestinationPolicyService;
};

/** A 2xx response, with the time the exchange took. */
type DeliveryAttempt = {
  readonly responseStatus: number;
  readonly durationMs: number;
};

/**
 * One delivery attempt. A non-2xx response, a permanent configuration problem
 * and a transport failure all fail with `WebhookDeliveryError`, so callers can
 * apply a retry policy instead of re-implementing the loop.
 */
const attemptDelivery = (
  input: DeliveryAttemptInput,
): Effect.Effect<DeliveryAttempt, WebhookDeliveryError, HttpClient.HttpClient> =>
  Effect.gen(function* () {
    const startedAt = Date.now();
    const policy = yield* WebhookUrlPolicy;
    const urlProblem = deliveryUrlProblem(input.endpoint, policy);

    if (urlProblem)
      return yield* Effect.fail(
        new WebhookDeliveryError({ message: urlProblem, responseStatus: null, retryable: false }),
      );

    // Syntax alone is not enough: resolve the hostname now and reject any
    // answer that is not a public address. The resolver cache keeps this cheap
    // for repeated deliveries to the same endpoint.
    const destination =
      input.destination ?? (yield* WebhookDestinationPolicy);
    const destinationCheck = yield* destination.check(input.endpoint.url);

    if (!destinationCheck.ok)
      return yield* Effect.fail(
        new WebhookDeliveryError({
          message: destinationCheck.message,
          responseStatus: null,
          retryable: destinationCheck.retryable,
        }),
      );

    const secret = yield* Crypto.openSecret(input.authSecret, input.endpoint.secret).pipe(
      Effect.mapError(
        () =>
          new WebhookDeliveryError({
            message: "Signing secret could not be opened",
            responseStatus: null,
            retryable: false,
          }),
      ),
    );

    const delivered = yield* postWebhook({
      url: input.endpoint.url,
      secret,
      payload: input.payload,
    });

    // Redirects are never followed, so any non-2xx status is a failed delivery.
    if (delivered.responseStatus < 200 || delivered.responseStatus >= 300)
      return yield* Effect.fail(
        new WebhookDeliveryError({
          message: `Endpoint responded with HTTP ${delivered.responseStatus}`,
          responseStatus: delivered.responseStatus,
          retryable: retryableResponseStatus(delivered.responseStatus),
        }),
      );

    return { responseStatus: delivered.responseStatus, durationMs: Date.now() - startedAt };
  });

const outcomeFromResult = (
  result: Result.Result<DeliveryAttempt, WebhookDeliveryError>,
  startedAt: number,
): WebhookDeliveryOutcome =>
  Result.isSuccess(result)
    ? {
        status: "succeeded",
        responseStatus: result.success.responseStatus,
        error: null,
        durationMs: result.success.durationMs,
      }
    : {
        status: "failed",
        responseStatus: result.failure.responseStatus,
        error: result.failure.message,
        durationMs: Math.max(0, Date.now() - startedAt),
      };

/** Deliver once and record the outcome as a value; used outside the dispatcher. */
const attemptOutcome = (
  input: DeliveryAttemptInput,
): Effect.Effect<WebhookDeliveryOutcome, never, HttpClient.HttpClient> => {
  const startedAt = Date.now();

  return attemptDelivery(input).pipe(
    Effect.result,
    Effect.map((result) => outcomeFromResult(result, startedAt)),
  );
};

const recordDelivery = (
  db: Db["Service"],
  input: {
    readonly endpoint: WebhookEndpointRow;
    readonly payload: WebhookPayload;
    readonly outcome: WebhookDeliveryOutcome;
    readonly attempt: number;
    readonly now: Date;
  },
) =>
  Effect.gen(function* () {
    const id = WebhookDeliveryId.make();

    yield* db.insert(s.webhookDelivery).values({
      id,
      endpointId: input.endpoint.id,
      organizationId: input.endpoint.organizationId,
      event: input.payload.type,
      eventId: input.payload.id,
      payload: input.payload,
      status: input.outcome.status,
      attempt: input.attempt,
      responseStatus: input.outcome.responseStatus,
      error: input.outcome.error,
      createdAt: input.now,
    });
    yield* db
      .update(s.webhookEndpoint)
      .set({
        lastDeliveryAt: input.now,
        lastDeliveryStatus: input.outcome.status,
        consecutiveFailures:
          input.outcome.status === "succeeded"
            ? 0
            : Math.max(1, (input.endpoint.consecutiveFailures ?? 0) + 1),
        updatedAt: input.now,
      })
      .where(eq(s.webhookEndpoint.id, input.endpoint.id));

    return id;
  }).pipe(
    recoverBestEffort<string | undefined>((cause) =>
      Effect.logWarning(
        `Failed to record webhook delivery for ${input.endpoint.id}: ${String(cause)}`,
      ).pipe(Effect.as(undefined)),
    ),
  );

const updateEndpointDelivery = (
  db: Db["Service"],
  endpoint: WebhookEndpointRow,
  outcome: WebhookDeliveryOutcome,
  now: Date,
) =>
  db
    .update(s.webhookEndpoint)
    .set({
      lastDeliveryAt: now,
      lastDeliveryStatus: outcome.status,
      consecutiveFailures:
        outcome.status === "succeeded" ? 0 : Math.max(1, (endpoint.consecutiveFailures ?? 0) + 1),
      updatedAt: now,
    })
    .where(eq(s.webhookEndpoint.id, endpoint.id));

/**
 * Persist one delivery row per matching endpoint before the request path
 * acknowledges the event. `attempt: 0` means durably queued but not attempted;
 * the existing maintenance retry pass can recover these rows after a crash.
 */
export const enqueueWebhookEvent = (
  db: Db["Service"],
  event: WebhookEventInput,
  options: WebhookDeliveryOptions = {},
): Effect.Effect<ReadonlyArray<string>, unknown> =>
  Effect.gen(function* () {
    if (!options.authSecret) return [];
    const { enqueueConcurrency } = yield* WebhookDeliveryConfig;
    const payload = buildWebhookPayload(event, options.now);
    const endpoints = yield* db
      .select()
      .from(s.webhookEndpoint)
      .where(
        and(
          eq(s.webhookEndpoint.organizationId, event.organizationId),
          eq(s.webhookEndpoint.enabled, true),
        ),
      );
    const matching = endpoints.filter((endpoint) => eventMatchesFilters(endpoint, payload.type));
    const now = options.now ?? new Date();
    const rows = matching.map((endpoint) => ({
      id: WebhookDeliveryId.make(),
      endpointId: endpoint.id,
      organizationId: endpoint.organizationId,
      event: payload.type,
      eventId: payload.id,
      payload,
      status: "failed" as const,
      attempt: 0,
      responseStatus: null,
      error: null,
      createdAt: now,
    }));

    // One multi-row insert per batch instead of one insert per endpoint, so
    // the statement count grows with batches rather than the endpoint count.
    yield* Effect.forEach(
      chunk(rows, ENQUEUE_BATCH_SIZE),
      (batch) =>
        Effect.gen(function* () {
          yield* db.insert(s.webhookDelivery).values(batch);
        }),
      { concurrency: Math.max(1, Math.floor(enqueueConcurrency)), discard: true },
    );

    return rows.map((row) => row.id);
  });

/** Deliver and complete a row previously written by {@link enqueueWebhookEvent}. */
export const deliverQueuedWebhook = (
  db: Db["Service"],
  deliveryId: string,
  options: WebhookDeliveryOptions = {},
): Effect.Effect<void, unknown, HttpClient.HttpClient> =>
  Effect.gen(function* () {
    // One joined read replaces the delivery query plus the endpoint query the
    // job used to issue for every queued row.
    const [found] = yield* db
      .select({ delivery: s.webhookDelivery, endpoint: s.webhookEndpoint })
      .from(s.webhookDelivery)
      .leftJoin(
        s.webhookEndpoint,
        and(
          eq(s.webhookEndpoint.id, s.webhookDelivery.endpointId),
          eq(s.webhookEndpoint.organizationId, s.webhookDelivery.organizationId),
        ),
      )
      .where(eq(s.webhookDelivery.id, deliveryId))
      .limit(1);

    const row = found?.delivery;
    const endpoint = found?.endpoint;

    if (!row || row.attempt !== 0) return;

    const payload = Schema.decodeUnknownOption(WebhookPayload)(row.payload);

    if (!endpoint || !endpoint.enabled || Option.isNone(payload)) return;
    const now = options.now ?? new Date();
    const outcome: WebhookDeliveryOutcome = options.authSecret
      ? yield* attemptOutcome({
          endpoint,
          payload: payload.value,
          authSecret: options.authSecret,
          destination: options.destination,
        })
      : {
          status: "failed",
          responseStatus: null,
          error: "Webhook signing is not configured on this deployment",
          durationMs: 0,
        };

    yield* db
      .update(s.webhookDelivery)
      .set({
        status: outcome.status,
        attempt: 1,
        responseStatus: outcome.responseStatus,
        error: outcome.error,
      })
      .where(eq(s.webhookDelivery.id, deliveryId));
    yield* updateEndpointDelivery(db, endpoint, outcome, now);
  });

/**
 * Deliver one event to one endpoint, recording the outcome. Never fails.
 */
const deliverToEndpoint = (
  db: Db["Service"],
  endpoint: WebhookEndpointRow,
  payload: WebhookPayload,
  options: WebhookDeliveryOptions,
) =>
  Effect.gen(function* () {
    if (!options.authSecret) return;
    const now = options.now ?? new Date();
    const { attempts, retryBaseDelayMs } = yield* WebhookDeliveryConfig;
    const attemptCount = Math.max(1, Math.floor(attempts));
    const startedAt = Date.now();
    let usedAttempt = 0;

    const delivered = yield* Effect.suspend(() => {
      usedAttempt += 1;

      return attemptDelivery({
        endpoint,
        payload,
        authSecret: options.authSecret!,
        destination: options.destination,
      });
    }).pipe(
      // Only transient failures are retried, and the wait between attempts
      // grows exponentially with jitter so a flapping endpoint is not hammered.
      Effect.retry({
        while: (error) => error.retryable,
        schedule: webhookRetrySchedule(attemptCount, retryBaseDelayMs),
      }),
      Effect.result,
    );

    yield* recordDelivery(db, {
      endpoint,
      payload,
      outcome: outcomeFromResult(delivered, startedAt),
      attempt: Math.max(1, usedAttempt),
      now,
    });
  });

/**
 * Deliver an event to every enabled endpoint in the organisation whose filter
 * matches. Endpoint failures are isolated and the effect never fails.
 */
export const dispatchWebhookEvent = (
  db: Db["Service"],
  event: WebhookEventInput,
  options: WebhookDeliveryOptions = {},
): Effect.Effect<void, never, HttpClient.HttpClient> =>
  Effect.gen(function* () {
    if (!options.authSecret) return;
    const { concurrency } = yield* WebhookDeliveryConfig;
    const payload = buildWebhookPayload(event, options.now);

    const endpoints = yield* db
      .select()
      .from(s.webhookEndpoint)
      .where(
        and(
          eq(s.webhookEndpoint.organizationId, event.organizationId),
          eq(s.webhookEndpoint.enabled, true),
        ),
      );

    const matching = endpoints.filter((endpoint) => eventMatchesFilters(endpoint, payload.type));

    if (matching.length === 0) return;
    yield* Effect.forEach(
      matching,
      (endpoint) => deliverToEndpoint(db, endpoint, payload, options),
      {
        concurrency: Math.max(1, Math.floor(concurrency)),
        discard: true,
      },
    );
  }).pipe(
    recoverBestEffort<void>((cause) =>
      Effect.logWarning(`Webhook dispatch failed for ${event.type}: ${String(cause)}`),
    ),
  );

/**
 * Send an explicit test delivery. Unlike `dispatchWebhookEvent`, this returns
 * the outcome so the dashboard can show it immediately.
 */
export const sendTestWebhook = (
  db: Db["Service"],
  endpoint: WebhookEndpointRow,
  options: WebhookDeliveryOptions = {},
): Effect.Effect<WebhookDeliveryOutcome, never, HttpClient.HttpClient> =>
  Effect.gen(function* () {
    const now = options.now ?? new Date();

    const payload = buildWebhookPayload(
      {
        organizationId: endpoint.organizationId,
        type: WEBHOOK_TEST_EVENT,
        data: {
          message: "This is a test delivery from Mattrax",
          targetType: "webhook_endpoint",
          targetId: endpoint.id,
        },
        id: newEventId(),
      },
      now,
    );

    if (!options.authSecret) {
      const outcome: WebhookDeliveryOutcome = {
        status: "failed",
        responseStatus: null,
        error: "Webhook signing is not configured on this deployment",
        durationMs: 0,
      };

      yield* recordDelivery(db, { endpoint, payload, outcome, attempt: 1, now });

      return outcome;
    }

    const outcome = yield* attemptOutcome({
      endpoint,
      payload,
      authSecret: options.authSecret!,
      destination: options.destination,
    });

    yield* recordDelivery(db, { endpoint, payload, outcome, attempt: 1, now });

    return outcome;
  });

/**
 * Re-send a stored delivery payload to its endpoint.
 *
 * The payload keeps its `id`, so the receiver sees the same
 * `X-Mattrax-Delivery` header and can dedupe a replay against the original.
 * A new delivery row records the replay separately; the original row is never
 * mutated. Never fails: the outcome is returned and callers surface it.
 */
export type WebhookReplayResult = {
  /** Row id of the replay attempt; null when the row could not be written. */
  readonly deliveryId: string | null;
  readonly outcome: WebhookDeliveryOutcome;
};

export const replayWebhookDelivery = (
  db: Db["Service"],
  input: { readonly endpoint: WebhookEndpointRow; readonly payload: WebhookPayload },
  options: WebhookDeliveryOptions = {},
): Effect.Effect<WebhookReplayResult, never, HttpClient.HttpClient> =>
  Effect.gen(function* () {
    const now = options.now ?? new Date();

    const outcome: WebhookDeliveryOutcome = options.authSecret
      ? yield* attemptOutcome({
          endpoint: input.endpoint,
          payload: input.payload,
          authSecret: options.authSecret!,
          destination: options.destination,
        })
      : {
          status: "failed",
          responseStatus: null,
          error: "Webhook signing is not configured on this deployment",
          durationMs: 0,
        };

    const deliveryId = yield* recordDelivery(db, {
      endpoint: input.endpoint,
      payload: input.payload,
      outcome,
      attempt: 1,
      now,
    });

    return { deliveryId: deliveryId ?? null, outcome };
  });

export type WebhookRetryOptions = WebhookDeliveryOptions & {
  /** Attempts already recorded on the row may not exceed this. Defaults to 3. */
  readonly maxAttempts?: number;
  /** Rows examined per maintenance run. Defaults to 100. */
  readonly limit?: number;
  /** Only retry rows younger than this. Defaults to 24 hours. */
  readonly maxAgeHours?: number;
};

export type WebhookRetryResult = {
  readonly retried: number;
  readonly succeeded: number;
  readonly failed: number;
};

/**
 * Retry recent failed deliveries a bounded number of times. Called by daily
 * maintenance; never throws.
 */
export const retryFailedWebhookDeliveries = (
  db: Db["Service"],
  options: WebhookRetryOptions = {},
): Effect.Effect<WebhookRetryResult, never, HttpClient.HttpClient> =>
  Effect.gen(function* () {
    const result = { retried: 0, succeeded: 0, failed: 0 };

    if (!options.authSecret) return result;
    const { concurrency } = yield* WebhookDeliveryConfig;
    const now = options.now ?? new Date();
    const maxAttempts = Math.max(1, Math.floor(options.maxAttempts ?? MAX_ATTEMPTS));
    const limit = Math.max(1, Math.floor(options.limit ?? 100));
    const cutoff = new Date(now.getTime() - (options.maxAgeHours ?? 24) * 60 * 60 * 1000);

    // Join the endpoint up front: the retry pass previously issued one
    // endpoint query per delivery row in addition to this read.
    const found = yield* db
      .select({ delivery: s.webhookDelivery, endpoint: s.webhookEndpoint })
      .from(s.webhookDelivery)
      .leftJoin(
        s.webhookEndpoint,
        and(
          eq(s.webhookEndpoint.id, s.webhookDelivery.endpointId),
          eq(s.webhookEndpoint.organizationId, s.webhookDelivery.organizationId),
        ),
      )
      .where(
        and(
          eq(s.webhookDelivery.status, "failed"),
          lt(s.webhookDelivery.attempt, maxAttempts),
          gte(s.webhookDelivery.createdAt, cutoff),
        ),
      )
      .orderBy(asc(s.webhookDelivery.createdAt))
      .limit(limit);

    yield* Effect.forEach(
      found,
      ({ delivery: row, endpoint }) =>
        Effect.gen(function* () {
          if (!row || !endpoint || !endpoint.enabled) return;
          const payload = Schema.decodeUnknownOption(WebhookPayload)(row.payload);

          if (Option.isNone(payload)) return;
          result.retried += 1;

          const outcome = yield* attemptOutcome({
            endpoint,
            payload: payload.value,
            authSecret: options.authSecret!,
            destination: options.destination,
          });

          const attempt = row.attempt + 1;

          if (outcome.status === "succeeded") result.succeeded += 1;
          else result.failed += 1;
          yield* db
            .update(s.webhookDelivery)
            .set({
              status: outcome.status,
              attempt,
              responseStatus: outcome.responseStatus,
              error: outcome.error,
            })
            .where(eq(s.webhookDelivery.id, row.id));
          yield* db
            .update(s.webhookEndpoint)
            .set({
              lastDeliveryAt: now,
              lastDeliveryStatus: outcome.status,
              consecutiveFailures:
                outcome.status === "succeeded"
                  ? 0
                  : Math.max(1, (endpoint.consecutiveFailures ?? 0) + 1),
              updatedAt: now,
            })
            .where(eq(s.webhookEndpoint.id, endpoint.id));
        }).pipe(
          recoverBestEffort<void>((cause) =>
            Effect.logWarning(`Webhook retry failed for ${row?.id ?? "unknown"}: ${String(cause)}`),
          ),
        ),
      {
        concurrency: Math.max(1, Math.floor(concurrency)),
        discard: true,
      },
    );

    return result;
  }).pipe(
    recoverBestEffort<WebhookRetryResult>((cause) =>
      Effect.logWarning(`Webhook retry pass failed: ${String(cause)}`).pipe(
        Effect.as({ retried: 0, succeeded: 0, failed: 0 }),
      ),
    ),
  );

/** Maximum delivery rows changed by one retention statement. */
const WEBHOOK_DELIVERY_PRUNE_BATCH = 500;

/** Delete delivery rows older than the retention window in bounded batches. */
export const pruneWebhookDeliveries = (
  db: Db["Service"],
  options: { readonly now?: Date; readonly retentionDays?: number } = {},
): Effect.Effect<number> =>
  Effect.gen(function* () {
    const retentionDays = options.retentionDays ?? RETENTION_DAYS;

    if (retentionDays <= 0) return 0;
    const now = options.now ?? new Date();
    const cutoff = new Date(now.getTime() - retentionDays * 24 * 60 * 60 * 1000);
    let deleted = 0;

    while (true) {
      const result = yield* db
        .delete(s.webhookDelivery)
        .where(lt(s.webhookDelivery.createdAt, cutoff))
        .limit(WEBHOOK_DELIVERY_PRUNE_BATCH);
      const affectedRows = Number(result.affectedRows);

      deleted += affectedRows;
      if (affectedRows < WEBHOOK_DELIVERY_PRUNE_BATCH) return deleted;
    }
  }).pipe(recoverBestEffort<number>(() => Effect.succeed(0)));

export const WEBHOOK_DELIVERY_TIMEOUT_MS = DEFAULT_TIMEOUT_MS;

export const WEBHOOK_MAX_RETRY_ATTEMPTS = MAX_ATTEMPTS;

export const WEBHOOK_RETRY_BASE_DELAY_MS = DEFAULT_RETRY_BASE_DELAY_MS;

export const WEBHOOK_DELIVERY_RETENTION_DAYS = RETENTION_DAYS;

/**
 * Map the low-cardinality system audit action to the public webhook event.
 * Actions that are not customer-facing deliberately have no mapping.
 */
export const webhookEventForAuditAction = (action: string): WebhookEventType | null => {
  switch (action) {
    case "device.enrolled":
      return "device.enrolled";
    case "device.checked_out":
    // Administrative deletion is a removal from the tenant's fleet even
    // though no checkout was received.
    // falls through
    case "device.deleted":
      return "device.unenrolled";
    case "device.command_failed":
      return "device.command_failed";
    case "device.declaration_invalid":
      return "device.declaration_invalid";
    case "device.push_invalid_token":
      return "device.push_invalid_token";
    case "device.compliance_changed":
      return "device.compliance_changed";
    default:
      return null;
  }
};
