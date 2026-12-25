import { Effect, Layer } from "effect";
import type { Schema } from "effect";
import { HttpRouter, HttpServer, HttpServerRequest, HttpServerResponse } from "effect/http";
import { BadRequest, Unauthorized } from "./api";
import type { ApiError } from "./api";
import { errorResponse } from "./errors";
import {
  CLAIM_PATH,
  HEALTH_PATH,
  ID_TOKEN_PATH,
  MY_TENANTS_PATH,
  STRIPE_WEBHOOK_PATH,
  TENANT_GRANTS_PATH,
  TENANTS_PATH,
  VENDOR_CERTIFICATE_PATH,
  VENDOR_CSR_PATH,
} from "./paths";
import { claimServer, myTenants, tenantDetail } from "./tenants";
import { pendingCsrPem, uploadVendorCertificate } from "./vendor";
import { ServicesConfig } from "./platform";
import { ClaimRequest, IdTokenRequest, issueIdToken, issueTenantGrant, refuseCrossOrigin, sessionAccount, signAuthorizeToken, TenantGrantRequest } from "./grants";
import { handleStripeWebhook, startBilling } from "./billing";

export const MAX_BODY_BYTES = 64 * 1024;

export const requireSameOrigin = Effect.gen(function* () {
  const request = yield* HttpServerRequest.HttpServerRequest;
  const config = yield* ServicesConfig;
  const origin = request.headers.origin;
  if (origin !== new URL(config.publicUrl).origin) {
    return yield* Effect.fail(new Unauthorized({ code: "cross_origin", message: "This request must come from the Mattrax services site." }));
  }
});

const route = <E extends ApiError, R>(method: "GET" | "POST", path: `/${string}`, handler: Effect.Effect<HttpServerResponse.HttpServerResponse, E, R>) =>
  Layer.unwrap(
    Effect.gen(function* () {
      const context = yield* Effect.context<Exclude<R, HttpRouter.Provided>>();
      return HttpRouter.add(
        method,
        path,
        handler.pipe(
          Effect.catch((error: ApiError) => Effect.succeed(errorResponse(error))),
          Effect.provide(context),
        ),
      );
    }),
  );

function VendorRoutes() {
  return Layer.mergeAll(
    route(
      "GET",
      VENDOR_CSR_PATH,
      Effect.gen(function* () {
        const pem = yield* pendingCsrPem();
        return HttpServerResponse.text(pem, {
          contentType: "application/pkcs10",
          headers: { "content-disposition": 'attachment; filename="mattrax-vendor.certSigningRequest"' },
        });
      }),
    ),
    route(
      "POST",
      VENDOR_CERTIFICATE_PATH,
      Effect.gen(function* () {
        yield* requireSameOrigin;
        const request = yield* HttpServerRequest.HttpServerRequest;
        const body = yield* request.text.pipe(Effect.mapError(() => new BadRequest({ code: "invalid_request", message: "Could not read the request body." })));
        const ip = request.headers["cf-connecting-ip"]?.trim() || null;
        return HttpServerResponse.jsonUnsafe(yield* uploadVendorCertificate(body, ip));
      }),
    ),
  );
}

const jsonBody = <A>(schema: Schema.ConstraintDecoder<A>) =>
  HttpServerRequest.schemaBodyJson(schema).pipe(
    Effect.mapError(() => new BadRequest({ code: "invalid_request", message: "The request body is not valid JSON of the expected shape." })),
  );

function AccountTokenRoutes() {
  return Layer.mergeAll(
    route(
      "POST",
      ID_TOKEN_PATH,
      Effect.gen(function* () {
        yield* refuseCrossOrigin;
        const account = yield* sessionAccount;
        const input = yield* jsonBody(IdTokenRequest);
        return HttpServerResponse.jsonUnsafe(yield* issueIdToken(account, input));
      }),
    ),
    route(
      "POST",
      CLAIM_PATH,
      Effect.gen(function* () {
        yield* requireSameOrigin;
        const account = yield* sessionAccount;
        const input = yield* jsonBody(ClaimRequest);
        const request = yield* HttpServerRequest.HttpServerRequest;
        return HttpServerResponse.jsonUnsafe(yield* claimServer(account, input, request.headers["cf-connecting-ip"]?.trim() || null));
      }),
    ),
    route(
      "GET",
      MY_TENANTS_PATH,
      Effect.gen(function* () {
        const account = yield* sessionAccount;
        return HttpServerResponse.jsonUnsafe(yield* myTenants(account));
      }),
    ),
    route(
      "GET",
      `${TENANTS_PATH}/:server/:tenant`,
      Effect.gen(function* () {
        const account = yield* sessionAccount;
        const params = yield* HttpRouter.params;
        return HttpServerResponse.jsonUnsafe(yield* tenantDetail(account, params.server ?? "", params.tenant ?? ""));
      }),
    ),
    route(
      "POST",
      `${TENANTS_PATH}/:server/:tenant/billing`,
      Effect.gen(function* () {
        yield* requireSameOrigin;
        const account = yield* sessionAccount;
        const params = yield* HttpRouter.params;
        return HttpServerResponse.jsonUnsafe(yield* startBilling(account, params.server ?? "", params.tenant ?? "", signAuthorizeToken(account)));
      }),
    ),
    route(
      "POST",
      STRIPE_WEBHOOK_PATH,
      Effect.gen(function* () {
        const request = yield* HttpServerRequest.HttpServerRequest;
        const payload = yield* request.text.pipe(Effect.mapError(() => new BadRequest({ code: "invalid_request", message: "The request body could not be read." })));
        return HttpServerResponse.jsonUnsafe(yield* handleStripeWebhook(payload, request.headers["stripe-signature"]));
      }),
    ),
    route(
      "POST",
      TENANT_GRANTS_PATH,
      Effect.gen(function* () {
        yield* refuseCrossOrigin;
        const account = yield* sessionAccount;
        const input = yield* jsonBody(TenantGrantRequest);
        return HttpServerResponse.jsonUnsafe(yield* issueTenantGrant(account, input));
      }),
    ),
  );
}

export const EMPTY_ERROR_BODIES: Record<number, { _tag: string; code: string; message: string }> = {
  400: { _tag: "BadRequest", code: "invalid_request", message: "The request is malformed or has invalid fields." },
  404: { _tag: "NotFound", code: "not_found", message: "Not found." },
  500: { _tag: "InternalServerError", code: "internal_error", message: "Something went wrong." },
};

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

export function bodyTooLarge(request: Request): Response | null {
  const length = Number(request.headers.get("content-length") ?? "0");
  if (!Number.isFinite(length) || length <= MAX_BODY_BYTES) return null;
  return Response.json(
    { _tag: "PayloadTooLarge", code: "too_large", message: "Request body is too large." },
    { status: 413, headers: { "cache-control": "no-store" } },
  );
}

const HealthRoute = HttpRouter.add("GET", HEALTH_PATH, HttpServerResponse.jsonUnsafe({ ok: true }));

export const ServicesRoutes = Layer.mergeAll(VendorRoutes(), AccountTokenRoutes(), HealthRoute).pipe(Layer.provide(HttpServer.layerServices));
