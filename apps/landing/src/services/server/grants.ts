import { Effect, Schema } from "effect";
import { HttpServerRequest } from "effect/http";
import { Forbidden, Unauthorized } from "../base/api";
import { AuthInstance } from "../auth/auth-instance";
import { invalidRequest, notFound, nowSeconds, servicesUnavailable, tooManyRequests } from "../platform/common";
import { BurstLimit, ServicesConfig } from "../platform/platform";
import { isKeyId } from "../trust/signing";
import { Connections } from "../tenancy/connections";
import { parseTenantId } from "../base/tenant-ids";
import { dpopThumbprint, ID_TOKEN_TTL_SECONDS, idToken, TENANT_GRANT_TTL_SECONDS, tenantGrantToken } from "../trust/tokens";
import { ID_TOKEN_PATH } from "../base/paths";
import { recordRoute } from "../tenancy/tenants";
import type { Account, SignedTokenRequest } from "../trust/tokens";

export const IdTokenRequest = Schema.Struct({ audience: Schema.String });
export const TenantGrantRequest = Schema.Struct({ server_key: Schema.String, tenant_id: Schema.String });

const requestHeaders = Effect.map(
  HttpServerRequest.HttpServerRequest,
  (request) => new Headers(Object.entries(request.headers).filter((entry): entry is [string, string] => typeof entry[1] === "string")),
);

export const refuseCrossOrigin = Effect.gen(function* () {
  const request = yield* HttpServerRequest.HttpServerRequest;
  const config = yield* ServicesConfig;
  const origin = request.headers.origin;
  if (origin !== undefined && origin !== new URL(config.publicUrl).origin) {
    return yield* new Unauthorized({ code: "cross_origin", message: "This request must come from the Mattrax services site." });
  }
});

export const sessionAccount = Effect.gen(function* () {
  const auth = yield* AuthInstance;
  const headers = yield* requestHeaders;
  const session = yield* Effect.tryPromise(() => auth.api.getSession({ headers })).pipe(Effect.orDie);
  if (!session) return yield* new Unauthorized({ code: "unauthorized", message: "Sign in to continue." });
  const account: Account = {
    id: session.user.id,
    name: session.user.name,
    email: session.user.email,
    emailVerified: session.user.emailVerified,
  };
  return account;
});

const sign = (token: SignedTokenRequest) =>
  Effect.gen(function* () {
    const auth = yield* AuthInstance;
    const body = token.typ === undefined ? { claims: token.claims } : { claims: token.claims, typ: token.typ };
    const result = yield* Effect.tryPromise(() => auth.api.signMattraxToken({ body })).pipe(
      Effect.tapError((error) => Effect.logError("Signing a token failed", error)),
      Effect.mapError(() => servicesUnavailable()),
    );
    return result.token;
  });

const issuer = Effect.map(ServicesConfig, (config) => new URL(config.publicUrl).origin);

export const issueIdToken = Effect.fn("tokens.idToken")(function* (account: Account, input: typeof IdTokenRequest.Type) {
  const audience = input.audience;
  if (!isKeyId(audience)) return yield* invalidRequest("The audience must be a server key ID like sha256:<hex>.");
  const now = yield* nowSeconds;
  const request = yield* HttpServerRequest.HttpServerRequest;
  const config = yield* ServicesConfig;
  const proof = request.headers.dpop;
  const jkt = proof === undefined ? null : yield* Effect.promise(() => dpopThumbprint(proof, "POST", new URL(ID_TOKEN_PATH, config.publicUrl).toString(), now));
  if (!jkt) return yield* invalidRequest("A DPoP proof of the key to bind the token to is required.");
  const token = yield* sign(idToken({ issuer: yield* issuer, audience, account, jkt, now }));
  yield* recordRoute(account.id, audience);
  return { id_token: token, expires_at: now + ID_TOKEN_TTL_SECONDS };
});

export const issueTenantGrant = Effect.fn("tokens.tenantGrant")(function* (account: Account, input: typeof TenantGrantRequest.Type) {
  if (!account.emailVerified) {
    return yield* new Forbidden({ code: "email_unverified", message: "Verify your email address before creating a tenant." });
  }
  if (!isKeyId(input.server_key)) return yield* invalidRequest("The server key must be a key ID like sha256:<hex>.");
  const tenantId = parseTenantId(input.tenant_id);
  if (!tenantId) return yield* invalidRequest("The tenant ID must be `tnt_` followed by a ULID.");
  const limiter = yield* BurstLimit;
  if (!(yield* limiter.allow(`tenant-grant:${account.id}`))) {
    return yield* tooManyRequests("Too many tenant grants. Try again in a minute.");
  }
  const connections = yield* Connections;
  const origin = yield* connections.origin(input.server_key);
  if (!origin) {
    return yield* notFound("This server isn't connected to Mattrax Cloud Services. Start it with Mattrax Cloud Services on, then try again.");
  }
  const now = yield* nowSeconds;
  const grant = yield* sign(tenantGrantToken({ issuer: yield* issuer, serverKey: input.server_key, tenantId, account, now }));
  return { grant, expires_at: now + TENANT_GRANT_TTL_SECONDS, origin };
});
