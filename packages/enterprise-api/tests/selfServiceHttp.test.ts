import { Effect, Layer } from "effect";
import { HttpRouter, HttpServer } from "effect/http";
import { HttpApi, HttpApiBuilder } from "effect/http-api";
import { describe, expect, it } from "vitest";
import { EnterpriseService, enterpriseSelfServiceApi } from "@mattrax/enterprise-domain";
import { enterpriseSelfServiceHandlers } from "@mattrax/enterprise-api";
import { makeHttpHandler } from "./helpers.js";

/** The portal group keeps the public /api prefix and its exact paths. */
const makeHandler = () => {
  const portal = {
    enabled: false,
    settings: { enabled: false, links: [] },
    devices: [],
    applications: [],
    scripts: [],
    capabilities: [],
  };

  const service = {
    getSelfServicePortal: () => Effect.succeed(portal),
    getSelfServiceAdmin: () => Effect.succeed({ settings: portal.settings, items: [] }),
    patchSelfServiceSettings: () => Effect.succeed({ settings: portal.settings, items: [] }),
    patchSelfServiceApplication: () => Effect.succeed({ settings: portal.settings, items: [] }),
    patchSelfServiceScript: () => Effect.succeed({ settings: portal.settings, items: [] }),
    installSelfServiceApplication: () =>
      Effect.succeed({ status: "ok" as const, queued: 1, skipped: 0 }),
    runSelfServiceScript: () => Effect.succeed({ queued: 1, skipped: 0, targets: [] }),
  };

  const api = HttpApi.make("SelfServiceHttpTest").add(enterpriseSelfServiceApi);

  const layer = HttpApiBuilder.layer(api).pipe(
    Layer.provide(
      HttpApiBuilder.group(api, "EnterpriseSelfService", (handlers) =>
        enterpriseSelfServiceHandlers(handlers),
      ),
    ),
    Layer.provide(Layer.succeed(EnterpriseService, service as any)),
    Layer.provide(HttpRouter.layer),
    Layer.provide(HttpServer.layerServices),
  );

  return makeHttpHandler(layer);
};

describe("self-service HTTP contract", () => {
  it("serves the portal under /api", async () => {
    const handler = makeHandler();

    const response = await handler(
      new Request("http://localhost/api/v1/tenants/org-1/self-service"),
    );

    expect(response.status).toBe(200);
    await expect(response.json()).resolves.toMatchObject({ enabled: false, devices: [] });
  });

  it("serves an install with its device payload", async () => {
    const handler = makeHandler();

    const response = await handler(
      new Request("http://localhost/api/v1/tenants/org-1/self-service/applications/app-1/install", {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({ deviceId: "device-1" }),
      }),
    );

    expect(response.status).toBe(200);
    await expect(response.json()).resolves.toMatchObject({ status: "ok", queued: 1 });
  });

  it("does not serve the group without the /api prefix", async () => {
    const handler = makeHandler();

    const response = await handler(new Request("http://localhost/v1/tenants/org-1/self-service"));

    expect(response.status).toBe(404);
  });
});
