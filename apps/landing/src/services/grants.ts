import { Effect, Schema } from "effect";
import { HttpServerRequest } from "effect/http";
import { Forbidden, Unauthorized } from "./api";
import { AuthInstance } from "./auth-instance";
import { invalidRequest, normaliseOrigin, nowSeconds, servicesUnavailable, tooManyRequests } from "./common";
import { BurstLimit, ServicesConfig } from "./platform";
import { TenantStore } from "./tenant-store";
import { grantKey, grantServers } from "./tenants";
import { AUTHORIZE_TYP, ID_TOKEN_TTL_SECONDS, idToken, parseTenantId, TENANT_GRANT_TTL_SECONDS, tenantGrantToken } from "./tokens";
import type { Account, SignedTokenRequest } from "./tokens";

export const IdTokenRequest = Schema.Struct({ audience: Schema.String });
export const TenantGrantRequest = Schema.Struct({ server: Schema.String, tenant_id: Schema.String });
export const ClaimRequest = Schema.Struct({ code: Schema.String });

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

export const signIdToken = (account: Account) => (audience: string) =>
  Effect.gen(function* () {
    return yield* sign(idToken({ issuer: yield* issuer, audience, account, now: yield* nowSeconds }));
  });

export const signAuthorizeToken = (account: Account) => (audience: string) =>
  Effect.gen(function* () {
    return yield* sign(idToken({ issuer: yield* issuer, audience, account, now: yield* nowSeconds, typ: AUTHORIZE_TYP }));
  });

export const issueIdToken = Effect.fn("tokens.idToken")(function* (account: Account, input: typeof IdTokenRequest.Type) {
  const audience = normaliseOrigin(input.audience);
  if (!audience) return yield* invalidRequest("The audience must be a Mattrax server origin.");
  const now = yield* nowSeconds;
  const token = yield* sign(idToken({ issuer: yield* issuer, audience, account, now }));
  return { id_token: token, expires_at: now + ID_TOKEN_TTL_SECONDS };
});

export const issueTenantGrant = Effect.fn("tokens.tenantGrant")(function* (account: Account, input: typeof TenantGrantRequest.Type) {
  if (!account.emailVerified) {
    return yield* new Forbidden({ code: "email_unverified", message: "Verify your email address before creating a tenant." });
  }
  const server = normaliseOrigin(input.server);
  if (!server) return yield* invalidRequest("The server must be a Mattrax server origin.");
  const tenantId = parseTenantId(input.tenant_id);
  if (!tenantId) return yield* invalidRequest("The tenant ID must be `tnt_` followed by a ULID.");
  const limiter = yield* BurstLimit;
  if (!(yield* limiter.allow(`tenant-grant:${account.id}`))) {
    return yield* tooManyRequests("Too many tenant grants. Try again in a minute.");
  }
  const store = yield* TenantStore;
  const servers = yield* grantServers(account, yield* store.serversByOrigin(server));
  const serverKey = grantKey(servers, account.id);
  if (serverKey === null) {
    return yield* new Forbidden({
      code: "not_allowed",
      message:
        servers.length === 0
          ? "This server has not connected to Mattrax Cloud Services yet. Start it with Mattrax Cloud Services on, then try again."
          : "Only the account that claimed this server, or an account with tenants:write on one of its tenants, can create tenants on it. Claim the server with the link in its logs.",
    });
  }
  const now = yield* nowSeconds;
  const grant = yield* sign(tenantGrantToken({ issuer: yield* issuer, server, serverKey, tenantId, account, now }));
  return { grant, expires_at: now + TENANT_GRANT_TTL_SECONDS };
});