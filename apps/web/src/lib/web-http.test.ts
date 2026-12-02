import { Effect } from "effect";
import { HttpClient, HttpClientRequest } from "effect/http";
import { describe, expect, it } from "vitest";
import { installGlobals } from "../../../../packages/config/testing/globals.ts";
import { registerPostHogReader } from "./posthog-context";
import { webHttpClientLayer, withApplicationAnalytics } from "./web-http";

const get = (url: string) =>
  Effect.runPromise(
    Effect.gen(function* () {
      const client = yield* HttpClient.HttpClient;
      const response = yield* client.get(url);

      return yield* response.text;
    }).pipe(Effect.provide(webHttpClientLayer)),
  );

describe("browser transport identity", () => {
  it("supplies the same client instance on every provide", () => {
    // The typed-client cache keys on resolved transport identity, so a layer
    // that rebuilt its client per provide would defeat it.
    const first = Effect.runSync(Effect.provide(HttpClient.HttpClient, webHttpClientLayer));
    const second = Effect.runSync(Effect.provide(HttpClient.HttpClient, webHttpClientLayer));

    expect(first).toBe(second);
  });

  it("resolves fetch when a request runs instead of pinning the first one", async () => {
    const seen: string[] = [];
    const fake = (label: string) => async () => {
      seen.push(label);
      return new Response(label);
    };

    let restore = installGlobals({ fetch: fake("first") });

    try {
      expect(await get("https://example.test/one")).toBe("first");

      restore();
      restore = installGlobals({ fetch: fake("second") });

      expect(await get("https://example.test/two")).toBe("second");
    } finally {
      restore();
    }

    // The transport must forward to the live global; caching the reference's
    // default value would strand the second request on the first fetch.
    expect(seen).toEqual(["first", "second"]);
  });
});

describe("application analytics headers", () => {
  it("adds correlation headers only to same-origin API requests", () => {
    registerPostHogReader(() => ({ distinctId: "account-1", sessionId: "session-1" }));
    const request = withApplicationAnalytics(
      HttpClientRequest.get("/api/v1/me", { headers: { "x-existing": "yes" } }),
    );

    expect(request.headers["x-posthog-distinct-id"]).toBe("account-1");
    expect(request.headers["x-posthog-session-id"]).toBe("session-1");
    expect(request.headers["x-existing"]).toBe("yes");

    const asset = withApplicationAnalytics(HttpClientRequest.get("/catalog/apple.json"));
    expect(asset.headers["x-posthog-distinct-id"]).toBeUndefined();
  });
});
