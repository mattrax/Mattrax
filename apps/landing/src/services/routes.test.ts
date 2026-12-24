import { Context, Effect, Layer } from "effect";
import { HttpRouter } from "effect/http";
import { describe, expect, it } from "vite-plus/test";
import Stripe from "stripe";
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
    stripe: new Stripe("sk_test_unused"),
    stripeWebhookSecret: "whsec_test",
    run,
    rateLimit: async () => true,
    waitUntil: () => {},
  });
  const app = ServicesRoutes.pipe(Layer.provide(Layer.merge(services, Layer.succeed(AuthInstance, auth))));
  const { handler } = HttpRouter.toWebHandler(app, { disableLogger: true });
  return (request: Request) => handler(request, Context.empty() as never);
};

const handle = build();
const json = async (response: Response) => ({ status: response.status, body: await response.json<{ [key: string]: Json }>() });

describe("services routes", () => {
  it("answers health and serves the OpenAPI document", async () => {
    const health = await json(await handle(new Request("https://mattrax.app/services/api/v1/health")));
    expect(health).toEqual({ status: 200, body: { ok: true } });
    const spec = await handle(new Request("https://mattrax.app/services/api/v1/openapi.json"));
    expect(spec.status).toBe(200);
  });

  it("provides the services plain routes need", async () => {
    const response = await json(await handle(new Request("https://mattrax.app/services/vendor/csr")));
    expect(response).toMatchObject({ status: 404, body: { _tag: "NotFound", code: "not_found" } });
  });

  it("refuses the dashboard API without a session", async () => {
    const response = await json(await handle(new Request("https://mattrax.app/services/api/v1/me/organizations")));
    expect(response.status).toBe(401);
    expect(response.body).toMatchObject({ _tag: "Unauthorized", code: "unauthorized" });
  });

  it("refuses dashboard mutations from another origin before reading the session", async () => {
    const response = await json(
      await handle(
        new Request("https://mattrax.app/services/api/v1/link-approvals", {
          method: "POST",
          headers: { "content-type": "application/json", origin: "https://evil.example.com" },
          body: JSON.stringify({
            organization_id: "org_contoso",
            origin: "https://pki.example.com",
            tenant_id: "contoso",
            name: "Contoso",
            key_sha256: "0".repeat(64),
            requested_by: "admin@contoso.example",
            state: "opaque-state",
          }),
        }),
      ),
    );
    expect(response.status).toBe(401);
    expect(response.body).toMatchObject({ code: "cross_origin" });
  });

  it("refuses a signed server call that carries no signature", async () => {
    const publicKey = Buffer.alloc(1952).toString("base64");
    const body = JSON.stringify({ code: "ABCD-EFGH-JKLM", public_key: publicKey, origin: "https://pki.example.com", tenant_id: "contoso" });
    const response = await json(
      await handle(
        new Request("https://mattrax.app/services/api/v1/tenant-links/complete", {
          method: "POST",
          headers: { "content-type": "application/json" },
          body,
        }),
      ),
    );
    expect(response.status).toBe(401);
    expect(response.body).toMatchObject({ _tag: "Unauthorized", code: "signature_invalid" });
  });
});
