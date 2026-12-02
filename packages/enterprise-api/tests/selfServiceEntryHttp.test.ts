import { Effect, Layer } from "effect";
import { HttpRouter, HttpServer } from "effect/http";
import { HttpApi, HttpApiBuilder } from "effect/http-api";
import { describe, expect, it } from "vitest";
import { EnterpriseService, enterpriseSelfServiceEntryApi } from "@mattrax/enterprise-domain";
import { enterpriseSelfServiceEntryHandlers } from "@mattrax/enterprise-api";
import { makeHttpHandler } from "./helpers.js";

/**
 * The end-user portal is a separate group addressed by the published tenant
 * slug, not by the member-scoped tenant id. Its paths are part of the contract:
 * a customer links directly to them.
 */
const makeHandler = () => {
  const portal = {
    state: "ok" as const,
    tenantName: "Acme",
    tenantSlug: "acme",
    settings: { enabled: true, links: [] },
    devices: [],
    applications: [],
    scripts: [],
    capabilities: [],
  };

  const service = {
    getSelfServiceEntry: () => Effect.succeed(portal),
    installSelfServiceEntryApplication: () =>
      Effect.succeed({ status: "ok" as const, queued: 1, skipped: 0 }),
    runSelfServiceEntryScript: () => Effect.succeed({ queued: 1, skipped: 0, targets: [] }),
  };

  const api = HttpApi.make("SelfServiceEntryHttpTest").add(enterpriseSelfServiceEntryApi);

  const layer = HttpApiBuilder.layer(api).pipe(
    Layer.provide(
      HttpApiBuilder.group(api, "EnterpriseSelfServiceEntry", (handlers) =>
        enterpriseSelfServiceEntryHandlers(handlers),
      ),
    ),
    Layer.provide(Layer.succeed(EnterpriseService, service as any)),
    Layer.provide(HttpRouter.layer),
    Layer.provide(HttpServer.layerServices),
  );

  return makeHttpHandler(layer);
};

describe("self-service end-user HTTP contract", () => {
  it("serves the portal under the tenant slug", async () => {
    const response = await makeHandler()(new Request("http://localhost/api/v1/self-service/acme"));

    expect(response.status).toBe(200);
    await expect(response.json()).resolves.toMatchObject({
      state: "ok",
      tenantSlug: "acme",
    });
  });

  it("serves install and run actions under the tenant slug", async () => {
    const handler = makeHandler();

    const install = await handler(
      new Request("http://localhost/api/v1/self-service/acme/applications/app-1/install", {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({ deviceId: "device-1" }),
      }),
    );

    expect(install.status).toBe(200);
    await expect(install.json()).resolves.toMatchObject({ status: "ok", queued: 1 });

    const run = await handler(
      new Request("http://localhost/api/v1/self-service/acme/scripts/script-1/run", {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({ deviceId: "device-1" }),
      }),
    );

    expect(run.status).toBe(200);
    await expect(run.json()).resolves.toMatchObject({ queued: 1 });
  });

  it("does not serve the group without the /api prefix", async () => {
    const response = await makeHandler()(new Request("http://localhost/v1/self-service/acme"));

    expect(response.status).toBe(404);
  });
});
