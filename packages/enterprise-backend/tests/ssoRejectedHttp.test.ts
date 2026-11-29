import { Effect, Layer } from "effect";
import { HttpRouter, HttpServer } from "effect/http";
import { describe, expect, it } from "vitest";
import { Http } from "@yielded/auth";
import { makeAppAuth, SsoRejected } from "@mattrax/enterprise-domain";

const origin = "https://app.test";

/**
 * The real auth group, mounted the way the application mounts it. Only the
 * generated auth service is stubbed, so the test observes the library's actual
 * status and Failure envelope rather than a bespoke endpoint schema.
 */
const makeHandler = () => {
  // SAFETY: the domain helper hides the library's private service type; the
  // same value is the Context key and the service the handler resolves.
  const appAuth = makeAppAuth(origin) as any;
  const authHttp = Http.make(appAuth, {
    origin,
    cookie: { name: "__Host-mattrax_session" },
  });

  const layer = authHttp.routes().pipe(
    // SAFETY: the group builds one table for every action; this test invokes
    // only the SSO action, whose real failure contract is SsoRejected.
    Layer.provide(
      Layer.succeed(appAuth, {
        ssoSignIn: () => Effect.fail(new SsoRejected({ message: "SSO assertion expired" })),
      } as never),
    ),
    Layer.provide(HttpRouter.layer),
    Layer.provide(HttpServer.layerServices),
  );

  return HttpRouter.toWebHandler(layer as Layer.Layer<HttpRouter.HttpRouter>).handler;
};

describe("SsoRejected HTTP body", () => {
  it("keeps the tag and message in the real auth Failure envelope", async () => {
    const response = await makeHandler()(
      new Request(`${origin}/api/v1/ssoSignIn`, {
        method: "POST",
        headers: {
          "content-type": "application/json",
          origin,
          "x-effect-auth-csrf": "1",
        },
        body: JSON.stringify({ token: "expired-assertion" }),
      }),
    );

    expect(response.status).toBe(400);
    await expect(response.json()).resolves.toEqual({
      _tag: "Failure",
      error: { _tag: "SsoRejected", message: "SSO assertion expired" },
    });
  });
});
