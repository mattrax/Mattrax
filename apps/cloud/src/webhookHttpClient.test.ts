import { describe, expect, it } from "vitest";
import { Effect, Layer } from "effect";
import { FetchHttpClient, HttpRouter, HttpServerResponse } from "effect/http";
import { sealSecret } from "@mattrax/crypto";
import { dispatchWebhookEvent } from "@mattrax/mdm-core";
import { WebhookDestinationPolicyTest } from "@mattrax/mdm-core/testing";

const authSecret = "raw-route-webhook-secret";

/**
 * A raw HttpRouter route has no HttpApi handler context of its own. The client
 * must therefore be merged into the layer output; providing it only to layer
 * construction leaves the request fiber without a client and the best-effort
 * dispatch silently does nothing.
 */
describe("HttpClient in raw route context", () => {
  it("lets a raw route reach webhook delivery", async () => {
    const calls: Array<string> = [];
    const fetch: typeof globalThis.fetch = async (input) => {
      calls.push(String(input));

      return new Response("ok", { status: 200 });
    };
    const endpoint = {
      id: "wh_1",
      organizationId: "org-1",
      url: "https://hooks.example.com/mattrax",
      secret: await sealSecret(authSecret, "whsec_test_secret"),
      secretPrefix: "cret",
      description: null,
      eventFilters: [],
      enabled: true,
      lastDeliveryAt: null,
      lastDeliveryStatus: null,
      consecutiveFailures: 0,
      createdAt: new Date("2026-11-11T10:00:00.000Z"),
      updatedAt: new Date("2026-11-11T10:00:00.000Z"),
    };
    // SAFETY: dispatch only uses these Drizzle query chains.
    const db = {
      select: () => ({
        from: () => ({ where: () => Effect.succeed([endpoint]) }),
      }),
      insert: () => ({ values: () => Effect.void }),
      update: () => ({ set: () => ({ where: () => Effect.void }) }),
    } as never;
    const route = HttpRouter.add(
      "GET",
      "/raw",
      Effect.gen(function* () {
        yield* dispatchWebhookEvent(
          db,
          { organizationId: "org-1", type: "device.enrolled" },
          { authSecret },
        );

        return HttpServerResponse.text("ok");
      }),
    );
    const { handler } = HttpRouter.toWebHandler(
      route.pipe(
        Layer.provideMerge(
          FetchHttpClient.layer.pipe(Layer.provide(Layer.succeed(FetchHttpClient.Fetch, fetch))),
        ),
        Layer.provideMerge(WebhookDestinationPolicyTest),
      ),
    );

    const response = await handler(new Request("https://mattrax.test/raw"));

    expect(response.status).toBe(200);
    expect(calls).toEqual(["https://hooks.example.com/mattrax"]);
  });
});
