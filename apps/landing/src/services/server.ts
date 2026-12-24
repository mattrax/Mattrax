/**
 * Effect routes for the Cloud Services API at `/services/api`, the OpenAPI
 * document and Scalar docs, and the vendor certificate renewal pages, which are
 * plain routes outside the versioned API. Better Auth is mounted by the worker.
 */
import { Effect, Layer } from "effect";
import type { Schema } from "effect";
import { HttpRouter, HttpServer, HttpServerRequest, HttpServerResponse } from "effect/http";
import { HttpApiBuilder } from "effect/http-api";
import { API_V1, BadRequest, ServicesApi, Unauthorized } from "./api";
import { API_PREFIX } from "./paths";
import type { ApiError } from "./api";
import { errorResponse } from "./errors";
import { createApproval, finishApproval, getLink, heartbeat, listLinks, completeLink, organizationsFor, revokeLink, signApnsCsr, unlinkMe } from "./links";
import type { CurrentUser } from "./links";
import { ID_TOKEN_PATH, TENANT_GRANTS_PATH, VENDOR_CERTIFICATE_PATH, VENDOR_CSR_PATH } from "./paths";
import { pendingCsrPem, uploadVendorCertificate } from "./vendor";
import { AuthInstance } from "./auth-instance";
import { ServicesConfig } from "./platform";
import { IdTokenRequest, issueIdToken, issueTenantGrant, refuseCrossOrigin, sessionAccount, TenantGrantRequest } from "./grants";

export const MAX_BODY_BYTES = 64 * 1024;

const SCALAR_VERSION = "1.88.2";
const SCALAR_INTEGRITY = "sha384-vKVX4PnhFVREy/cOisjGw8WYNsEQEIeg9rgRioa/oWYHDcL2dwfuvOcr5KPzWbnN";

export const sessionUser = Effect.gen(function* () {
  const request = yield* HttpServerRequest.HttpServerRequest;
  const auth = yield* AuthInstance;
  const headers = new Headers(Object.entries(request.headers).filter((entry): entry is [string, string] => typeof entry[1] === "string"));
  const session = yield* Effect.tryPromise(() => auth.api.getSession({ headers })).pipe(Effect.orDie);
  if (!session) return yield* Effect.fail(new Unauthorized({ code: "unauthorized", message: "Sign in to continue." }));
  const user: CurrentUser = { id: session.user.id, name: session.user.name, email: session.user.email };
  return user;
});

export const requireSameOrigin = Effect.gen(function* () {
  const request = yield* HttpServerRequest.HttpServerRequest;
  const config = yield* ServicesConfig;
  const origin = request.headers.origin;
  if (origin !== new URL(config.publicUrl).origin) {
    return yield* Effect.fail(new Unauthorized({ code: "cross_origin", message: "This request must come from the Mattrax services site." }));
  }
});

const SystemHandlers = HttpApiBuilder.group(ServicesApi, "system", (handlers) =>
  handlers.handle("health", () => Effect.succeed({ ok: true })),
);

const LinkHandlers = HttpApiBuilder.group(ServicesApi, "links", (handlers) =>
  handlers
    .handle("complete", ({ payload }) => completeLink(payload))
    .handle("heartbeat", ({ payload }) => heartbeat(payload))
    .handle("signApns", ({ payload }) => signApnsCsr(payload))
    .handle("unlink", () => unlinkMe()),
);

const ConsoleHandlers = HttpApiBuilder.group(ServicesApi, "console", (handlers) =>
  handlers
    .handle("listOrganizations", () => sessionUser.pipe(Effect.flatMap((user) => organizationsFor(user))))
    .handle("listLinks", ({ params }) => sessionUser.pipe(Effect.flatMap((user) => listLinks(user, params.org))))
    .handle("getLink", ({ params }) => sessionUser.pipe(Effect.flatMap((user) => getLink(user, params.link))))
    .handle("revokeLink", ({ params }) =>
      requireSameOrigin.pipe(Effect.andThen(sessionUser), Effect.flatMap((user) => revokeLink(user, params.link))),
    )
    .handle("createApproval", ({ payload }) =>
      requireSameOrigin.pipe(
        Effect.andThen(sessionUser),
        Effect.flatMap((user) => createApproval(user, payload, startCheckout)),
      ),
    )
    .handle("finishApproval", ({ params }) =>
      requireSameOrigin.pipe(Effect.andThen(sessionUser), Effect.flatMap((user) => finishApproval(user, params.approval))),
    ),
);

const startCheckout = (input: { approvalId: string; organizationId: string; user: CurrentUser }) =>
  Effect.gen(function* () {
    const auth = yield* AuthInstance;
    const config = yield* ServicesConfig;
    const request = yield* HttpServerRequest.HttpServerRequest;
    const headers = new Headers(Object.entries(request.headers).filter((entry): entry is [string, string] => typeof entry[1] === "string"));
    const result = yield* Effect.tryPromise(() =>
      auth.api.upgradeSubscription({
        headers,
        body: {
          plan: "services-self-hosted",
          referenceId: input.organizationId,
          customerType: "organization",
          successUrl: `${config.publicUrl}/services/link/finish?approval=${input.approvalId}`,
          cancelUrl: `${config.publicUrl}/services/link?cancelled=1`,
          disableRedirect: true,
        },
      }),
    ).pipe(Effect.orDie);
    return result.url ?? "";
  });

const route = <E extends ApiError, R>(method: "GET" | "POST", path: `/${string}`, handler: Effect.Effect<HttpServerResponse.HttpServerResponse, E, R>) =>
  Layer.unwrap(
    Effect.gen(function* () {
      const context = yield* Effect.context<Exclude<R, HttpServerRequest.HttpServerRequest>>();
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

const docsHtml = `<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>Mattrax Cloud Services API</title>
<link rel="icon" href="/favicon.ico">
</head>
<body>
<div id="app"></div>
<script src="https://cdn.jsdelivr.net/npm/@scalar/api-reference@${SCALAR_VERSION}/dist/browser/standalone.min.js" integrity="${SCALAR_INTEGRITY}" crossorigin="anonymous"></script>
<script>Scalar.createApiReference("#app", { url: "${API_V1}/openapi.json", agent: { disabled: true } });</script>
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

export const ServicesRoutes = Layer.mergeAll(
  HttpApiBuilder.layer(ServicesApi, { openapiPath: `${API_V1}/openapi.json` }).pipe(
    Layer.provide([SystemHandlers, LinkHandlers, ConsoleHandlers]),
  ),
  VendorRoutes(),
  AccountTokenRoutes(),
  DocsRoute,
).pipe(Layer.provide(HttpServer.layerServices));


