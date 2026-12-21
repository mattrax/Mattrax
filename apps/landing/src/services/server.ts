/**
 * Web handler for the services API at `/services/api/*`, with the OpenAPI
 * document at `/services/api/openapi.json` and Scalar docs at
 * `/services/api/docs`.
 */
import { Clock, Effect, Layer } from "effect";
import { HttpRouter, HttpServer, HttpServerRequest, HttpServerResponse } from "effect/http";
import { HttpApiBuilder } from "effect/http-api";
import { API_PREFIX, ServiceUnavailable, ServicesApi } from "./api";
import * as Apns from "./apns";
import { Mailer, ServicesConfig, Turnstile, Vendor } from "./platform";
import { ApnsStore } from "./store";

/** Requests with larger bodies are rejected before they are read. */
export const MAX_BODY_BYTES = 64 * 1024;

/** Scalar is loaded from jsDelivr, pinned and checked with SRI, so the Worker does not bundle it. */
const SCALAR_VERSION = "1.88.2";
const SCALAR_INTEGRITY = "sha384-vKVX4PnhFVREy/cOisjGw8WYNsEQEIeg9rgRioa/oWYHDcL2dwfuvOcr5KPzWbnN";

const remoteIp = Effect.map(HttpServerRequest.HttpServerRequest, (request) => {
  const ip = request.headers["cf-connecting-ip"]?.trim();
  return ip ? ip : null;
});

const ApnsHandlers = HttpApiBuilder.group(
  ServicesApi,
  "apns",
  Effect.fn(function* (handlers) {
    // Capture the services once, so each request only needs the request itself.
    const services = yield* Effect.context<ApnsStore | ServicesConfig | Mailer | Turnstile | Vendor>();
    const clock = yield* Clock.Clock;
    const provide = <A, E>(effect: Effect.Effect<A, E, ApnsStore | ServicesConfig | Mailer | Turnstile | Vendor>) =>
      effect.pipe(Effect.provideContext(services), Effect.provideService(Clock.Clock, clock));
    return handlers
      .handle("createLink", ({ payload }) => Effect.flatMap(remoteIp, (ip) => provide(Apns.createLink(payload, ip))))
      .handle("sendEmail", ({ params, payload }) =>
        Effect.flatMap(remoteIp, (ip) => provide(Apns.sendEmail(params.id, payload, ip))),
      )
      .handle("verifyCode", ({ params, payload }) =>
        Effect.flatMap(remoteIp, (ip) => provide(Apns.verifyCode(params.id, payload, ip))),
      )
      .handle("approve", ({ params, payload }) => provide(Apns.approve(params.id, payload.session_token)))
      .handle("getLink", ({ params, query }) => provide(Apns.getStatus(params.id, query.poll_token)))
      .handle("getLinkSummary", ({ params }) => provide(Apns.getSummary(params.id)));
  }),
);

const SystemHandlers = HttpApiBuilder.group(
  ServicesApi,
  "system",
  Effect.fn(function* (handlers) {
    const vendor = yield* Vendor;
    return handlers.handle("health", () =>
      vendor.identity.pipe(
        Effect.tapError((error) => Effect.logError("Vendor identity is unavailable", error.cause)),
        Effect.mapError(
          () => new ServiceUnavailable({ code: "unhealthy", message: "Vendor identity is missing or invalid." }),
        ),
        Effect.as({ ok: true }),
      ),
    );
  }),
);

const docsHtml = `<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>Mattrax services API</title>
<link rel="icon" href="/favicon.ico">
</head>
<body>
<div id="app"></div>
<script src="https://cdn.jsdelivr.net/npm/@scalar/api-reference@${SCALAR_VERSION}/dist/browser/standalone.min.js" integrity="${SCALAR_INTEGRITY}" crossorigin="anonymous"></script>
<script>Scalar.createApiReference("#app", { url: "${API_PREFIX}/openapi.json", agent: { disabled: true } });</script>
</body>
</html>
`;

const DocsRoute = HttpRouter.add(
  "GET",
  `${API_PREFIX}/docs`,
  HttpServerResponse.text(docsHtml, {
    contentType: "text/html; charset=utf-8",
    headers: { "cache-control": "public, max-age=300" },
  }),
);

/** The API routes. Needs the store, config, mailer, Turnstile and vendor services. */
export const ServicesRoutes = Layer.mergeAll(
  HttpApiBuilder.layer(ServicesApi, { openapiPath: `${API_PREFIX}/openapi.json` }).pipe(
    Layer.provide([ApnsHandlers, SystemHandlers]),
    Layer.provide(ApnsStore.layer),
  ),
  DocsRoute,
).pipe(Layer.provide(HttpServer.layerServices));

/**
 * Effect answers requests that fail decoding (400), unknown routes (404) and
 * defects (500) with an empty body. Give them the same `{ code, message }` shape as every other error.
 */
const EMPTY_ERROR_BODIES: Record<number, { _tag: string; code: string; message: string }> = {
  400: { _tag: "BadRequest", code: "invalid_request", message: "The request is malformed or has invalid fields." },
  404: { _tag: "NotFound", code: "not_found", message: "Not found." },
  500: { _tag: "InternalServerError", code: "internal_error", message: "Something went wrong." },
};

/** Fill empty error bodies, and mark every API response private, uncached and unsniffable. */
export async function finishApiResponse(response: Response): Promise<Response> {
  const headers = new Headers(response.headers);
  if (!headers.has("cache-control")) headers.set("cache-control", "no-store");
  headers.set("x-content-type-options", "nosniff");
  headers.set("referrer-policy", "no-referrer");
  const replacement = EMPTY_ERROR_BODIES[response.status];
  let body: BodyInit | null = response.body;
  if (replacement) {
    const text = await response.text();
    body = text;
    if (text.length === 0) {
      body = JSON.stringify(replacement);
      headers.set("content-type", "application/json");
      headers.delete("content-length");
    }
  }
  return new Response(body, { status: response.status, statusText: response.statusText, headers });
}

/** Reject bodies over {@link MAX_BODY_BYTES} using the declared length. */
export function bodyTooLarge(request: Request): Response | null {
  const length = Number(request.headers.get("content-length") ?? "0");
  if (!Number.isFinite(length) || length <= MAX_BODY_BYTES) return null;
  return Response.json(
    { _tag: "PayloadTooLarge", code: "payload_too_large", message: "Request body is too large." },
    { status: 413, headers: { "cache-control": "no-store" } },
  );
}
