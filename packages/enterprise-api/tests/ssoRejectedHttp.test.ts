import { Effect, Layer, Schema } from "effect";
import {
  HttpApi,
  HttpApiBuilder,
  HttpApiEndpoint,
  HttpApiGroup,
  HttpApiSchema,
} from "effect/http-api";
import { HttpRouter, HttpServer } from "effect/http";
import { describe, expect, it } from "vitest";
import { SsoRejected } from "@mattrax/enterprise-domain";
import { makeHttpHandler } from "./helpers.js";

const api = HttpApi.make("SsoRejectedHttpTest").add(
  HttpApiGroup.make("Auth").add(
    HttpApiEndpoint.post("ssoSignIn", "/v1/ssoSignIn", {
      error: SsoRejected.pipe(HttpApiSchema.status(401)),
      payload: Schema.Struct({ token: Schema.String }),
      success: Schema.Struct({ status: Schema.Literal("ok") }),
    }),
  ),
);

const makeHandler = () => {
  const layer = HttpApiBuilder.layer(api).pipe(
    Layer.provide(
      HttpApiBuilder.group(api, "Auth", (handlers) =>
        handlers.handle("ssoSignIn", () =>
          Effect.fail(new SsoRejected({ message: "SSO assertion expired" })),
        ),
      ),
    ),
    Layer.provide(HttpRouter.layer),
    Layer.provide(HttpServer.layerServices),
  );

  return makeHttpHandler(layer);
};

describe("SsoRejected HTTP body", () => {
  it("keeps the tag and operator-safe message on the wire", async () => {
    const response = await makeHandler()(
      new Request("http://localhost/v1/ssoSignIn", {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({ token: "expired-assertion" }),
      }),
    );

    expect(response.status).toBe(401);
    await expect(response.json()).resolves.toEqual({
      _tag: "SsoRejected",
      message: "SSO assertion expired",
    });
  });
});
