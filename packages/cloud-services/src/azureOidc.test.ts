import { Effect, Layer, Redacted, Schema } from "effect";
import { SecureRandom, Signature } from "effect/crypto";
import { FetchHttpClient } from "effect/http";
import { Jwk, Jwt } from "effect/jose";
import { describe, expect, it } from "vitest";
import { AzureOidc, AzureOidcLive, azureIssuer } from "./azureOidc.js";

const cryptoLayer = Signature.layerWebCrypto.pipe(Layer.provide(SecureRandom.layerWebCrypto));

const keyPair = await Effect.runPromise(
  Jwk.generateKeyPair({ algorithm: "RS256", kid: "test-key" }).pipe(Effect.provide(cryptoLayer)),
);
const signingKey = await Effect.runPromise(Jwk.importPrivate(keyPair.privateKey, "RS256"));

const Claims = Schema.Struct({
  iss: Schema.String,
  sub: Schema.String,
  aud: Schema.String,
  exp: Schema.Finite,
  iat: Schema.Finite,
  nonce: Schema.String,
  email: Schema.String,
  oid: Schema.String,
  name: Schema.String,
});

const tenantId = "tenant-1";
const issuer = azureIssuer(tenantId);
const clientId = "client-id";

describe("AzureOidc with effect/oauth", () => {
  it("uses the tenant endpoints, PKCE, and verifies the ID token", async () => {
    const requests: Array<{ readonly url: string; readonly body?: string }> = [];
    let nonce = "";

    const fetchImpl: typeof globalThis.fetch = async (input, init) => {
      const url = String(input);
      const body =
        init?.body === undefined ? undefined : await new Response(init.body as BodyInit).text();

      requests.push({ url, ...(body === undefined ? {} : { body }) });

      if (url.endsWith("/discovery/v2.0/keys")) {
        return Response.json({ keys: [keyPair.publicKey] });
      }

      if (url.endsWith("/oauth2/v2.0/token")) {
        const idToken = await Effect.runPromise(
          Jwt.sign(
            Claims,
            {
              iss: issuer,
              sub: "subject",
              aud: clientId,
              exp: Math.floor(Date.now() / 1000) + 300,
              iat: Math.floor(Date.now() / 1000),
              nonce,
              email: "owner@example.com",
              oid: "entra-object",
              name: "Owner",
            },
            signingKey,
            { kid: "test-key" },
          ).pipe(Effect.provide(cryptoLayer)),
        );

        return Response.json({
          access_token: "access-token",
          token_type: "Bearer",
          expires_in: 3600,
          id_token: Redacted.value(idToken),
        });
      }

      return new Response("not found", { status: 404 });
    };

    const httpClientLayer = FetchHttpClient.layer.pipe(
      Layer.provide(Layer.succeed(FetchHttpClient.Fetch, fetchImpl)),
    );

    const claims = await Effect.runPromise(
      Effect.gen(function* () {
        const azure = yield* AzureOidc;
        const options = { clientId, clientSecret: "client-secret" };
        const started = yield* azure.run(tenantId, options, (client) =>
          client.authorize({
            redirectUri: "https://app.test/api/v1/sso/azure/callback",
            scopes: ["profile", "email"],
            parameters: [["login_hint", "owner@example.com"]],
          }),
        );

        nonce = started.transaction.nonce ?? "";
        expect(nonce).not.toBe("");

        return yield* azure.run(tenantId, options, (client) =>
          client.callback(
            started.transaction,
            `https://app.test/api/v1/sso/azure/callback?code=code-1&state=${started.transaction.state}`,
          ),
        );
      }).pipe(Effect.provide(AzureOidcLive()), Effect.provide(httpClientLayer)),
    );

    expect(claims.claims.email).toBe("owner@example.com");
    expect(claims.claims.oid).toBe("entra-object");

    expect(requests.some((request) => request.url.includes(".well-known"))).toBe(false);

    const tokenRequest = requests.find((request) => request.url.endsWith("/oauth2/v2.0/token"));
    expect(tokenRequest?.body).toContain("grant_type=authorization_code");
    expect(tokenRequest?.body).toContain("code_verifier=");
    expect(tokenRequest?.body).toContain("client_secret=client-secret");
  });
});
