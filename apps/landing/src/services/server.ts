/**
 * Web handler for the services API at `/services/api/*`, with the OpenAPI
 * document at `/services/api/openapi.json` and Scalar docs at
 * `/services/api/docs`, plus the vendor certificate renewal endpoints under
 * `/services/vendor`, which are outside the versioned API.
 *
 * Browser POSTs (account login and the vendor upload) must carry an `Origin`
 * equal to `PUBLIC_URL`; signed server calls are not browser requests.
 */
import { Clock, Effect, Layer } from "effect";
import type { HttpServerRequest} from "effect/http";
import { HttpRouter, HttpServer, HttpServerResponse } from "effect/http";
import { HttpApiBuilder } from "effect/http-api";
import { API_PREFIX, BadRequest, ServicesApi } from './api';
import type { ApiError } from './api';
import { CHECKOUT_RETURN_PATH, STRIPE_WEBHOOK_PATH, VENDOR_CERTIFICATE_PATH, VENDOR_CSR_PATH } from "./paths";
import type { BurstLimit, Mailer, ServicesConfig, Vendor, VendorTrust } from "./platform";
import { logout, requireAccount, requireSameOrigin, startEmailLogin, verifyEmailLogin } from "./accounts";
import { checkoutReturn, handleStripeWebhook } from "./billing";
import {
  createHostedCheckout,
  createHostedLink,
  createHostedPortal,
  rekeyHostedLink,
  reportHostedUsage,
} from "./cloud";
import { LinkStore } from "./link-store";
import {
  approveLink,
  createLink,
  createPortalSession,
  createRekeyCode,
  createTenantCheckout,
  denyLink,
  getAccount,
  getAccountTenant,
  linkSummary,
  listTenants,
  rekeyLink,
  revokeTenant,
} from "./links";
import { AccountStore, AuditStore, VendorStore } from "./store";
import type { Stripe } from "./stripe";
import { getTenant, sendEmail, signApnsCsr, unlinkTenant } from "./tenant";
import { pendingCsrPem, uploadVendorCertificate, vendorHealth } from "./vendor";

/** Requests with larger bodies are rejected before they are read. */
export const MAX_BODY_BYTES = 64 * 1024;

/** Scalar is loaded from jsDelivr, pinned and checked with SRI, so the Worker does not bundle it. */
const SCALAR_VERSION = "1.88.2";
const SCALAR_INTEGRITY = "sha384-vKVX4PnhFVREy/cOisjGw8WYNsEQEIeg9rgRioa/oWYHDcL2dwfuvOcr5KPzWbnN";

type RouteServices =
  | VendorStore
  | AccountStore
  | AuditStore
  | LinkStore
  | ServicesConfig
  | Mailer
  | BurstLimit
  | VendorTrust
  | Vendor
  | Stripe;

/** Capture the services once, so each request only needs the request itself. */
const captureServices = Effect.gen(function* () {
  const services = yield* Effect.context<RouteServices>();
  const clock = yield* Clock.Clock;
  // The request itself is left for the router to provide.
  return <A, E, R extends RouteServices | HttpServerRequest.HttpServerRequest>(effect: Effect.Effect<A, E, R>) =>
    effect.pipe(Effect.provideContext(services), Effect.provideService(Clock.Clock, clock)) as Effect.Effect<
      A,
      E,
      Exclude<R, RouteServices>
    >;
});

const SystemHandlers = HttpApiBuilder.group(
  ServicesApi,
  "system",
  Effect.fn(function* (handlers) {
    const provide = yield* captureServices;
    return handlers.handle("health", () => provide(vendorHealth()));
  }),
);

const AuthHandlers = HttpApiBuilder.group(
  ServicesApi,
  "auth",
  Effect.fn(function* (handlers) {
    const provide = yield* captureServices;
    return handlers
      .handle("startEmailLogin", ({ payload }) => provide(requireSameOrigin.pipe(Effect.andThen(startEmailLogin(payload)))))
      .handle("verifyEmailLogin", ({ payload }) => provide(requireSameOrigin.pipe(Effect.andThen(verifyEmailLogin(payload)))))
      .handle("getSession", () => provide(requireAccount.pipe(Effect.map(({ id, email }) => ({ id, email })))))
      .handle("logout", () => provide(requireSameOrigin.pipe(Effect.andThen(logout()))));
  }),
);

const AccountHandlers = HttpApiBuilder.group(
  ServicesApi,
  "account",
  Effect.fn(function* (handlers) {
    const provide = yield* captureServices;
    const browser = <A, E, R extends RouteServices | HttpServerRequest.HttpServerRequest>(effect: Effect.Effect<A, E, R>) =>
      provide(requireSameOrigin.pipe(Effect.andThen(effect)));
    return handlers
      .handle("getAccount", () => provide(getAccount()))
      .handle("listTenants", () => provide(listTenants()))
      .handle("getAccountTenant", ({ params }) => provide(getAccountTenant(params.id)))
      .handle("createPortalSession", () => browser(createPortalSession()))
      .handle("createTenantCheckout", ({ params }) => browser(createTenantCheckout(params.id)))
      .handle("createRekeyCode", ({ params }) => browser(createRekeyCode(params.id)))
      .handle("revokeTenant", ({ params }) => browser(revokeTenant(params.id)));
  }),
);

const LinksHandlers = HttpApiBuilder.group(
  ServicesApi,
  "links",
  Effect.fn(function* (handlers) {
    const provide = yield* captureServices;
    const browser = <A, E, R extends RouteServices | HttpServerRequest.HttpServerRequest>(effect: Effect.Effect<A, E, R>) =>
      provide(requireSameOrigin.pipe(Effect.andThen(effect)));
    return handlers
      .handle("createLink", ({ payload }) => provide(createLink(payload)))
      .handle("getLinkSummary", ({ params }) => provide(linkSummary(params.id)))
      .handle("approveLink", ({ params, payload }) => browser(approveLink(params.id, payload)))
      .handle("denyLink", ({ params, payload }) => browser(denyLink(params.id, payload)))
      .handle("rekeyLink", ({ params, payload }) => provide(rekeyLink(params.id, payload)));
  }),
);

const TenantHandlers = HttpApiBuilder.group(
  ServicesApi,
  "tenant",
  Effect.fn(function* (handlers) {
    const provide = yield* captureServices;
    return handlers
      .handle("getTenant", () => provide(getTenant()))
      .handle("signApnsCsr", ({ payload }) => provide(signApnsCsr(payload)))
      .handle("sendEmail", ({ payload }) => provide(sendEmail(payload)))
      .handle("unlinkTenant", () => provide(unlinkTenant()));
  }),
);

const CloudHandlers = HttpApiBuilder.group(
  ServicesApi,
  "cloud",
  Effect.fn(function* (handlers) {
    const provide = yield* captureServices;
    return handlers
      .handle("createHostedLink", ({ payload }) => provide(createHostedLink(payload)))
      .handle("createHostedCheckout", ({ params }) => provide(createHostedCheckout(params.id)))
      .handle("createHostedPortal", ({ params }) => provide(createHostedPortal(params.id)))
      .handle("rekeyHostedLink", ({ params, payload }) => provide(rekeyHostedLink(params.id, payload)))
      .handle("reportHostedUsage", ({ params, payload }) => provide(reportHostedUsage(params.id, payload)));
  }),
);

const ERROR_STATUS: Record<ApiError["_tag"], number> = {
  BadRequest: 400,
  Unauthorized: 401,
  PaymentRequired: 402,
  Forbidden: 403,
  NotFound: 404,
  Conflict: 409,
  PayloadTooLarge: 413,
  TooManyRequests: 429,
  ServiceUnavailable: 503,
};

const errorResponse = (error: ApiError) =>
  HttpServerResponse.jsonUnsafe({ _tag: error._tag, code: error.code, message: error.message }, { status: ERROR_STATUS[error._tag] });

/** The renewal endpoints, Stripe's webhook and Checkout return are plain routes: they are not for the SDK. */
const VendorRoutes = Layer.unwrap(
  Effect.gen(function* () {
    const provide = yield* captureServices;
    const respond = <R extends RouteServices | HttpServerRequest.HttpServerRequest>(
      effect: Effect.Effect<HttpServerResponse.HttpServerResponse, ApiError, R>,
    ) =>
      provide(effect).pipe(Effect.catch((error) => Effect.succeed(errorResponse(error))));
    return Layer.mergeAll(
      HttpRouter.add(
        "GET",
        VENDOR_CSR_PATH,
        respond(
          pendingCsrPem().pipe(
            Effect.map((pem) =>
              HttpServerResponse.text(pem, {
                contentType: "application/pkcs10",
                headers: { "content-disposition": 'attachment; filename="mattrax-vendor.certSigningRequest"' },
              }),
            ),
          ),
        ),
      ),
      HttpRouter.add("POST", VENDOR_CERTIFICATE_PATH, (request) =>
        respond(
          Effect.gen(function* () {
            yield* requireSameOrigin;
            const body = yield* request.text.pipe(
              Effect.mapError(() => new BadRequest({ code: "invalid_request", message: "Could not read the request body." })),
            );
            const ip = request.headers["cf-connecting-ip"]?.trim() || null;
            return HttpServerResponse.jsonUnsafe(yield* uploadVendorCertificate(body, ip));
          }),
        ),
      ),
      // Stripe needs the raw body to check its signature, so this is not an HttpApi endpoint.
      HttpRouter.add("POST", STRIPE_WEBHOOK_PATH, (request) =>
        respond(
          Effect.gen(function* () {
            const body = yield* request.text.pipe(
              Effect.mapError(() => new BadRequest({ code: "invalid_request", message: "Could not read the request body." })),
            );
            yield* handleStripeWebhook(body, request.headers["stripe-signature"]);
            return HttpServerResponse.jsonUnsafe({ received: true });
          }),
        ),
      ),
      HttpRouter.add("GET", CHECKOUT_RETURN_PATH, (request) =>
        respond(checkoutReturn(new URL(request.originalUrl, "http://localhost").searchParams.get("session_id"))),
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

/** The API and renewal routes. Needs the database, config, mailer, burst limiter, trust store, vendor key and Stripe. */
export const ServicesRoutes = Layer.mergeAll(
  HttpApiBuilder.layer(ServicesApi, { openapiPath: `${API_PREFIX}/openapi.json` }).pipe(
    Layer.provide([SystemHandlers, AuthHandlers, AccountHandlers, LinksHandlers, TenantHandlers, CloudHandlers]),
  ),
  VendorRoutes,
  DocsRoute,
).pipe(
  Layer.provide([VendorStore.layer, AccountStore.layer, AuditStore.layer, LinkStore.layer]),
  Layer.provide(HttpServer.layerServices),
);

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
    { _tag: "PayloadTooLarge", code: "too_large", message: "Request body is too large." },
    { status: 413, headers: { "cache-control": "no-store" } },
  );
}
