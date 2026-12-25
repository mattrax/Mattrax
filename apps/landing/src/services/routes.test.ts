import { Context, Effect, Layer } from "effect";
import { HttpRouter } from "effect/http";
import { describe, expect, it } from "vite-plus/test";
import { createAuth } from "./auth";
import { AuthInstance } from "./auth-instance";
import { ServicesRoutes } from "./server";
import type { AppServices } from "./runtime";
import { migratedDatabase, testServices } from "./test-d1";

type Json = null | boolean | number | string | Json[] | { [key: string]: Json };

const build = () => {
  const db = migratedDatabase();
  const services = testServices(db);
  const run = <A, E>(effect: Effect.Effect<A, E, AppServices>) =>
    Effect.runPromise<A, E>(effect.pipe(Effect.provide(services)));
  const auth = createAuth({
    db,
    publicUrl: "https://mattrax.app",
    secret: "0123456789abcdef0123456789abcdef0123",
    run,
    rateLimit: async () => true,
    waitUntil: () => {},
  });
  const app = ServicesRoutes.pipe(Layer.provide(Layer.merge(services, Layer.succeed(AuthInstance, auth))));
  const { handler } = HttpRouter.toWebHandler(app, { disableLogger: true });
  return (request: Request) => handler(request, Context.empty());
};

const handle = build();
const json = async (response: Response) => ({ status: response.status, body: await response.json<{ [key: string]: Json }>() });

describe("services routes", () => {
  it("answers health", async () => {
    const health = await json(await handle(new Request("https://mattrax.app/services/api/v1/health")));
    expect(health).toEqual({ status: 200, body: { ok: true } });
  });

  it("provides the services plain routes need", async () => {
    const response = await json(await handle(new Request("https://mattrax.app/services/vendor/csr")));
    expect(response).toMatchObject({ status: 404, body: { _tag: "NotFound", code: "not_found" } });
  });

  it("refuses the tenant API without a session", async () => {
    for (const path of ["/services/api/me/tenants", `/services/api/tenants/sha256:${"a".repeat(64)}/tnt_01ARZ3NDEKTSV4RRFFQ69G5FAV`]) {
      const response = await json(await handle(new Request(`https://mattrax.app${path}`)));
      expect(response.status).toBe(401);
      expect(response.body).toMatchObject({ _tag: "Unauthorized", code: "unauthorized" });
    }
  });

  it("refuses tenant billing without a session and Stripe events without a signature", async () => {
    const billing = await json(
      await handle(new Request(`https://mattrax.app/services/api/tenants/sha256:${"a".repeat(64)}/tnt_01ARZ3NDEKTSV4RRFFQ69G5FAV/billing`, { method: "POST", headers: { origin: "https://mattrax.app" } })),
    );
    expect(billing.status).toBe(401);
    const webhook = await json(await handle(new Request("https://mattrax.app/services/api/stripe/webhook", { method: "POST", body: "{}" })));
    expect(webhook).toMatchObject({ status: 400, body: { code: "invalid_signature" } });
  });

  it("refuses a claim from another origin before reading the session", async () => {
    const response = await json(
      await handle(
        new Request("https://mattrax.app/services/api/claim", {
          method: "POST",
          headers: { "content-type": "application/json", origin: "https://evil.example.com" },
          body: JSON.stringify({ code: "ABCD-EFGH" }),
        }),
      ),
    );
    expect(response.status).toBe(401);
    expect(response.body).toMatchObject({ code: "cross_origin" });
  });
});
