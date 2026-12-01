import { describe, expect, it } from "vitest";
import { Effect, Layer } from "effect";
import { HttpRouter } from "effect/http";
import { AppleAssets } from "../assets.js";
import { appleMdmAssetRoutes } from "../handlers.js";
import { HttpClientTest } from "./httpClient.js";
import { mockManagementBackend } from "./helpers.js";

/**
 * This is the narrow-composition guard for issue #953: the asset route must be
 * buildable with `AppleAssets` and a management backend only. No check-in,
 * DDM, signature trust, vendor topic or profile configuration is provided.
 */
const handler = (backend: ReturnType<typeof mockManagementBackend>) => {
  const serviceLayer = AppleAssets.layer.pipe(Layer.provide(backend));

  return HttpRouter.toWebHandler(
    appleMdmAssetRoutes.pipe(Layer.provideMerge(serviceLayer), Layer.provideMerge(HttpClientTest)),
  ).handler;
};

describe("GET /mdm/apple/assets", () => {
  it("serves a signed asset with a bounded private cache policy", async () => {
    const bytes = new TextEncoder().encode("certificate");
    const backend = mockManagementBackend({
      getAppleAsset: () => Effect.succeed({ content: bytes, contentType: "application/pem" }),
    });
    const request = handler(backend);

    const response = await request(
      new Request("http://localhost/mdm/apple/assets/policy-1.certificate.asset?token=signed"),
    );

    expect(response.status).toBe(200);
    expect(response.headers.get("content-type")).toContain("application/pem");
    // The declaration carries a SHA-256 of these bytes and the signed URL
    // expires within the hour, so a short private cache is safe.
    expect(response.headers.get("cache-control")).toBe(
      "private, max-age=600, stale-while-revalidate=600",
    );
    expect(await response.text()).toBe("certificate");
  });

  it("does not cache a missing asset", async () => {
    const backend = mockManagementBackend({ getAppleAsset: () => Effect.succeed(null) });
    const request = handler(backend);

    const response = await request(
      new Request("http://localhost/mdm/apple/assets/missing.asset?token=signed"),
    );

    expect(response.status).toBe(404);
    expect(response.headers.get("cache-control")).toBeNull();
  });
});
