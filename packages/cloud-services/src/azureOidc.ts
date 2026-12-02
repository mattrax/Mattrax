import { Context, Effect, Layer } from "effect";
import { Digest, SecureRandom, Signature } from "effect/crypto";
import type { HttpClient } from "effect/http";
import { ClientAuth, Oidc } from "effect/oauth";

/** Entra's multi-tenant login host; every tenant is a separate issuer. */
export const AZURE_LOGIN_ORIGIN = "https://login.microsoftonline.com";

export const azureIssuer = (tenantId: string) =>
  `${AZURE_LOGIN_ORIGIN}/${encodeURIComponent(tenantId)}/v2.0`;

export type AzureOidcOptions = {
  readonly clientId: string;
  readonly clientSecret: string;
};

/**
 * One OpenID Connect client for one Entra tenant. Entra's issuer and endpoints
 * vary by tenant, so the client is built per tenant instead of sharing a
 * single application-wide registration.
 *
 * The client performs discovery on first use, adds PKCE and a fresh state and
 * nonce, and verifies the ID token against the tenant's JWKS. Callers only
 * decide where the browser goes and what an authenticated identity means.
 */
export const azureOidcLayer = (tenantId: string, options: AzureOidcOptions) => {
  const issuer = azureIssuer(tenantId);

  return Oidc.layer({
    // Entra's v2.0 endpoints are fixed per tenant. Supplying them skips a
    // discovery request on every sign-in and matches the URLs this flow used
    // before it moved to effect/oauth.
    server: {
      issuer,
      authorization_endpoint: `${issuer}/oauth2/v2.0/authorize`,
      token_endpoint: `${issuer}/oauth2/v2.0/token`,
      jwks_uri: `${issuer}/discovery/v2.0/keys`,
      userinfo_endpoint: `${issuer}/openid/userinfo`,
    },
    clientId: options.clientId,
    // Entra accepts client_secret_post, which is what the previous hand-rolled
    // exchange sent. Keeping it avoids a deployment change for existing apps.
    clientAuth: ClientAuth.secretPost(options.clientSecret),
    clockTolerance: "30 seconds",
  }).pipe(
    Layer.provide(
      Layer.mergeAll(
        SecureRandom.layerWebCrypto,
        Digest.layerWebCrypto,
        Signature.layerWebCrypto,
      ).pipe(Layer.provideMerge(SecureRandom.layerWebCrypto)),
    ),
  );
};

export type AzureOidcService = {
  /**
   * Run one operation against a client for this tenant. The client's
   * discovery and JWKS cache live only for the duration of the operation.
   */
  readonly run: <A, E>(
    tenantId: string,
    options: AzureOidcOptions,
    f: (client: Oidc.Client["Service"]) => Effect.Effect<A, E, HttpClient.HttpClient>,
  ) => Effect.Effect<A, E, HttpClient.HttpClient>;
};

export class AzureOidc extends Context.Service<AzureOidc, AzureOidcService>()(
  "mattrax/cloud-services/AzureOidc",
) {}

export const AzureOidcLive = (): Layer.Layer<AzureOidc> =>
  Layer.succeed(AzureOidc, {
    run: (tenantId, options, f) =>
      Effect.scoped(
        Effect.gen(function* () {
          const context = yield* Layer.build(azureOidcLayer(tenantId, options));

          return yield* f(Context.get(context, Oidc.Client));
        }),
      ),
  });

/**
 * Build a tenant client in a scope, run one operation, and discard the client
 * with that operation. Discovery and the remote JWKS live on the client, so
 * both are fetched at most once per call and never outlive it.
 */
export const withAzureOidcClient = <A, E>(
  tenantId: string,
  options: AzureOidcOptions,
  f: (client: Oidc.Client["Service"]) => Effect.Effect<A, E, HttpClient.HttpClient>,
): Effect.Effect<A, E, HttpClient.HttpClient | AzureOidc> =>
  Effect.flatMap(AzureOidc, (service) => service.run(tenantId, options, f));
