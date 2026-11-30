import { Data, Effect, Option, Schema, Stream } from "effect";
import { HttpRouter, HttpServerResponse } from "effect/http";
import type { HttpServerRequest } from "effect/http";
import { Layer } from "effect";

/**
 * A privacy-preserving PostHog ingestion proxy.
 *
 * A browser or API deployment can point its PostHog host at
 * `https://services.mattrax.app/ingest` instead of talking to PostHog
 * directly. Only `POST /ingest/batch/` is exposed: the proxy never forwards
 * arbitrary PostHog paths or client headers, strips any caller-supplied IP and
 * disables GeoIP enrichment, and caps both the request body and event count.
 *
 * The proxy is opt-in and only accepts the deployment's own project key. It is
 * meant for both browser (CORS/OPTIONS) and server-to-server use. Without
 * `POSTHOG_PROXY_ENABLED=true`, a valid HTTPS upstream and `POSTHOG_KEY` it
 * answers 404, so deployments that post directly to PostHog are unaffected.
 */

export const MAX_INGEST_BYTES = 1_000_000;
export const MAX_INGEST_EVENTS = 500;
export const INGEST_TIMEOUT_MS = 10_000;

const CORS_HEADERS = {
  "access-control-allow-origin": "*",
  "access-control-allow-methods": "POST, OPTIONS",
  "access-control-allow-headers": "content-type",
  "access-control-max-age": "86400",
} as const;

type JsonObject = { readonly [key: string]: Schema.Json };

const isJsonObject = (value: Schema.Json): value is JsonObject =>
  typeof value === "object" && value !== null && !Array.isArray(value);

const json = (body: Schema.Json, status = 200) =>
  HttpServerResponse.jsonUnsafe(body, { status, headers: CORS_HEADERS });

const problem = (message: string, status: number) => json({ message }, status);

export type PostHogProxyConfig = {
  readonly enabled: boolean;
  /** The deployment's PostHog project key; other projects are rejected. */
  readonly apiKey?: string;
  /** PostHog ingestion origin, for example `https://us.i.posthog.com`. */
  readonly upstream?: string;
  /** Test seam; production uses the global fetch. */
  readonly fetch?: typeof globalThis.fetch;
  readonly now?: () => number;
  readonly rateLimit?: { readonly limit: number; readonly windowSeconds: number };
};

type Counter = { count: number; resetAt: number };

/**
 * Per-isolate abuse backstop shared by every request in the isolate. A
 * Cloudflare Rate Limiting binding would be global; this map is still a hard
 * body/event cap and prevents one caller from turning the proxy into a relay.
 */
const ingestCounters = new Map<string, Counter>();

const createRateLimiter = (now: () => number, limit: number, windowSeconds: number) => {
  return (key: string): boolean => {
    const nowMs = now();
    const current = ingestCounters.get(key);

    if (!current || current.resetAt <= nowMs) {
      if (ingestCounters.size >= 10_000) {
        for (const [candidate, counter] of ingestCounters)
          if (counter.resetAt <= nowMs) ingestCounters.delete(candidate);
      }

      ingestCounters.set(key, { count: 1, resetAt: nowMs + windowSeconds * 1_000 });

      return true;
    }

    current.count += 1;

    return current.count <= limit;
  };
};

const callerKey = (request: HttpServerRequest.HttpServerRequest): string => {
  // Cloudflare sets this header at the edge; it is never forwarded upstream.
  return request.headers["cf-connecting-ip"]?.trim() || "unknown";
};

/** Remove caller-provided location data and disable PostHog GeoIP. */
const sanitizeEvent = (event: JsonObject) => {
  const properties = isJsonObject(event.properties) ? { ...event.properties } : {};

  delete properties.$ip;
  delete properties.$geoip_disable;
  properties.$geoip_disable = true;

  return { ...event, properties };
};

class IngestTooLarge extends Data.TaggedError("IngestTooLarge")<Record<never, never>> {}

/** Read at most the cap; a chunk that crosses it stops the stream immediately. */
const readLimitedBody = (request: HttpServerRequest.HttpServerRequest) =>
  Stream.runFoldEffect(
    request.stream,
    () => ({ chunks: [] as Uint8Array[], total: 0 }),
    (state, chunk) => {
      const total = state.total + chunk.byteLength;

      return total > MAX_INGEST_BYTES
        ? Effect.fail(new IngestTooLarge())
        : Effect.succeed({ chunks: [...state.chunks, chunk], total });
    },
  );

type ParsedBatch =
  | {
      readonly ok: true;
      readonly payload: { readonly api_key: string; readonly batch: ReadonlyArray<JsonObject> };
    }
  | { readonly ok: false; readonly status: number; readonly message: string };

const parseBatch = (body: Schema.Json, apiKey: string): ParsedBatch => {
  if (!isJsonObject(body)) return { ok: false, status: 400, message: "Invalid batch body." };

  const suppliedKey = body.api_key;

  if (typeof suppliedKey !== "string" || !suppliedKey.trim())
    return { ok: false, status: 400, message: "A PostHog api_key is required." };

  if (suppliedKey !== apiKey)
    return {
      ok: false,
      status: 403,
      message: "This ingestion proxy only accepts its own PostHog project key.",
    };

  const batch = body.batch;

  if (!Array.isArray(batch))
    return { ok: false, status: 400, message: "The batch field must be an array." };
  if (batch.length > MAX_INGEST_EVENTS)
    return {
      ok: false,
      status: 400,
      message: `At most ${MAX_INGEST_EVENTS} events are accepted per batch.`,
    };

  const events: JsonObject[] = [];

  for (const event of batch) {
    if (!isJsonObject(event))
      return { ok: false, status: 400, message: "Every batch entry must be an object." };

    events.push(sanitizeEvent(event));
  }

  return { ok: true, payload: { api_key: suppliedKey, batch: events } };
};

const upstreamBatchUrl = (upstream: string): string | undefined => {
  try {
    const url = new URL(upstream);

    if (url.protocol !== "https:") return undefined;

    return new URL("/batch/", url.origin).toString();
  } catch {
    return undefined;
  }
};

export const createPostHogProxyRoutes = (config: PostHogProxyConfig) => {
  const target = config.upstream ? upstreamBatchUrl(config.upstream) : undefined;
  const apiKey = config.apiKey?.trim();
  const enabled = config.enabled && target !== undefined && Boolean(apiKey);
  const send = config.fetch ?? globalThis.fetch;
  const allow = createRateLimiter(
    config.now ?? Date.now,
    config.rateLimit?.limit ?? 600,
    config.rateLimit?.windowSeconds ?? 60,
  );

  const batchRoute = HttpRouter.add("POST", "/ingest/batch/", (request) =>
    Effect.gen(function* () {
      if (!enabled || !target || !apiKey)
        return problem("PostHog ingestion proxy is not configured.", 404);

      if (!allow(callerKey(request)))
        return problem("Too many analytics batches. Try again shortly.", 429);

      const declared = Number(request.headers["content-length"]);
      if (Number.isFinite(declared) && declared > MAX_INGEST_BYTES)
        return problem("Analytics batch is too large.", 413);

      const body = yield* readLimitedBody(request).pipe(Effect.option);

      if (Option.isNone(body)) return problem("Analytics batch is too large.", 413);

      const decoded = yield* Effect.try({
        try: () => {
          const bytes = new Uint8Array(body.value.total);
          let offset = 0;

          for (const chunk of body.value.chunks) {
            bytes.set(chunk, offset);
            offset += chunk.byteLength;
          }

          return JSON.parse(new TextDecoder().decode(bytes)) as unknown;
        },
        catch: () => new Error("Analytics batch is not valid JSON."),
      }).pipe(Effect.option);

      if (Option.isNone(decoded)) return problem("Analytics batch is not valid JSON.", 400);

      const parsed = Option.getOrUndefined(Schema.decodeUnknownOption(Schema.Json)(decoded.value));

      if (parsed === undefined) return problem("Analytics batch is not valid JSON.", 400);

      const batch = parseBatch(parsed, apiKey);

      if (!batch.ok) return problem(batch.message, batch.status);

      const response = yield* Effect.tryPromise({
        try: () =>
          send(target, {
            method: "POST",
            // Deliberately forward no caller headers, including the client IP,
            // cookies, referer or user agent.
            headers: { "content-type": "application/json", accept: "application/json" },
            body: JSON.stringify(batch.payload),
            signal: AbortSignal.timeout(INGEST_TIMEOUT_MS),
          }),
        catch: () => new Error("PostHog is unavailable."),
      }).pipe(Effect.option);

      if (Option.isNone(response)) return problem("PostHog is temporarily unavailable.", 502);

      if (response.value.status >= 400 && response.value.status < 500)
        return problem("PostHog rejected the batch.", response.value.status);

      if (!response.value.ok) return problem("PostHog is temporarily unavailable.", 502);

      return json({ status: "ok" });
    }),
  );

  const optionsRoute = HttpRouter.add("OPTIONS", "/ingest/batch/", () =>
    Effect.succeed(
      enabled
        ? HttpServerResponse.empty({ status: 204, headers: CORS_HEADERS })
        : problem("PostHog ingestion proxy is not configured.", 404),
    ),
  );

  return Layer.mergeAll(batchRoute, optionsRoute);
};

export const postHogProxyRoutes = (config: PostHogProxyConfig) =>
  Layer.mergeAll(createPostHogProxyRoutes(config));
