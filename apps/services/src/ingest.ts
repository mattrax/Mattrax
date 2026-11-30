import { Effect, Option, Schema } from "effect";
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
 * The proxy is opt-in. Without `POSTHOG_PROXY_ENABLED=true` and a valid HTTPS
 * upstream it answers 404, so deployments that post directly to PostHog are
 * unaffected.
 */

export const MAX_INGEST_BYTES = 1_000_000;
export const MAX_INGEST_EVENTS = 500;
export const INGEST_TIMEOUT_MS = 10_000;

type JsonObject = { readonly [key: string]: Schema.Json };

const isJsonObject = (value: Schema.Json): value is JsonObject =>
  typeof value === "object" && value !== null && !Array.isArray(value);

const json = (body: Schema.Json, status = 200) => HttpServerResponse.jsonUnsafe(body, { status });

const problem = (message: string, status: number) => json({ message }, status);

export type PostHogProxyConfig = {
  readonly enabled: boolean;
  /** PostHog ingestion origin, for example `https://us.i.posthog.com`. */
  readonly upstream?: string;
  /** Test seam; production uses the global fetch. */
  readonly fetch?: typeof globalThis.fetch;
  readonly now?: () => number;
  readonly rateLimit?: { readonly limit: number; readonly windowSeconds: number };
};

type Counter = { count: number; resetAt: number };

/**
 * Per-isolate abuse backstop. Cloudflare's platform limiter is preferable but
 * the proxy must keep working on a deployment that has not configured one, and
 * the body/event caps remain the hard limits either way.
 */
const createRateLimiter = (now: () => number, limit: number, windowSeconds: number) => {
  const counters = new Map<string, Counter>();

  return (key: string): boolean => {
    const nowMs = now();
    const current = counters.get(key);

    if (!current || current.resetAt <= nowMs) {
      if (counters.size >= 10_000) {
        for (const [candidate, counter] of counters)
          if (counter.resetAt <= nowMs) counters.delete(candidate);
      }

      counters.set(key, { count: 1, resetAt: nowMs + windowSeconds * 1_000 });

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

const parseBatch = (
  body: Schema.Json,
):
  | {
      readonly ok: true;
      readonly payload: { readonly api_key: string; readonly batch: ReadonlyArray<JsonObject> };
    }
  | { readonly ok: false; readonly message: string } => {
  if (!isJsonObject(body)) return { ok: false, message: "Invalid batch body." };

  const apiKey = body.api_key;

  if (typeof apiKey !== "string" || !apiKey.trim())
    return { ok: false, message: "A PostHog api_key is required." };

  const batch = body.batch;

  if (!Array.isArray(batch)) return { ok: false, message: "The batch field must be an array." };
  if (batch.length > MAX_INGEST_EVENTS)
    return { ok: false, message: `At most ${MAX_INGEST_EVENTS} events are accepted per batch.` };

  const events: JsonObject[] = [];

  for (const event of batch) {
    if (!isJsonObject(event)) return { ok: false, message: "Every batch entry must be an object." };

    events.push(sanitizeEvent(event));
  }

  return { ok: true, payload: { api_key: apiKey, batch: events } };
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
  const enabled = config.enabled && target !== undefined;
  const send = config.fetch ?? globalThis.fetch;
  const allow = createRateLimiter(
    config.now ?? Date.now,
    config.rateLimit?.limit ?? 600,
    config.rateLimit?.windowSeconds ?? 60,
  );

  return HttpRouter.add("POST", "/ingest/batch/", (request) =>
    Effect.gen(function* () {
      if (!enabled || !target) return problem("PostHog ingestion proxy is not configured.", 404);

      if (!allow(callerKey(request)))
        return problem("Too many analytics batches. Try again shortly.", 429);

      const declared = Number(request.headers["content-length"]);
      if (Number.isFinite(declared) && declared > MAX_INGEST_BYTES)
        return problem("Analytics batch is too large.", 413);

      const bytes = yield* request.arrayBuffer.pipe(
        Effect.mapError(() => new Error("Could not read the analytics batch.")),
      );

      if (bytes.byteLength > MAX_INGEST_BYTES) return problem("Analytics batch is too large.", 413);

      const decoded = yield* Effect.try({
        try: () => JSON.parse(new TextDecoder().decode(bytes)) as unknown,
        catch: () => new Error("Analytics batch is not valid JSON."),
      }).pipe(Effect.option);

      if (Option.isNone(decoded)) return problem("Analytics batch is not valid JSON.", 400);

      const parsed = Option.getOrUndefined(Schema.decodeUnknownOption(Schema.Json)(decoded.value));

      if (parsed === undefined) return problem("Analytics batch is not valid JSON.", 400);

      const batch = parseBatch(parsed);

      if (!batch.ok) return problem(batch.message, 400);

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

      return json({ status: response.value.ok ? "ok" : "error" }, response.value.ok ? 200 : 502);
    }),
  );
};

export const postHogProxyRoutes = (config: PostHogProxyConfig) =>
  Layer.mergeAll(createPostHogProxyRoutes(config));
