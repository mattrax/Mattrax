import { createHmac } from "node:crypto";
import { Context, Effect, Layer } from "effect";
import { HttpRouter } from "effect/http";
import { describe, expect, it } from "vite-plus/test";
import { createAuth } from "../auth/auth";
import { AuthInstance } from "../auth/auth-instance";
import { ServicesRoutes } from "./server";
import type { AppServices } from "../tenancy/runtime";
import { migratedDatabase, testServices } from "../testing/test-d1";

type Json = null | boolean | number | string | Json[] | { [key: string]: Json };

const SECRET = "0123456789abcdef0123456789abcdef0123";

const build = () => {
  const db = migratedDatabase();
  const services = testServices(db);
  const run = <A, E>(effect: Effect.Effect<A, E, AppServices>) =>
    Effect.runPromise<A, E>(effect.pipe(Effect.provide(services)));
  const auth = createAuth({
    db,
    publicUrl: "https://mattrax.app",
    secret: SECRET,
    run,
    rateLimit: async () => true,
    waitUntil: () => {},
  });
  const app = ServicesRoutes.pipe(Layer.provide(Layer.merge(services, Layer.succeed(AuthInstance, auth))));
  const { handler } = HttpRouter.toWebHandler(app, { disableLogger: true });
  return { handle: (request: Request) => handler(request, Context.empty()), auth, db };
};

const { handle } = build();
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
    const response = await json(await handle(new Request("https://mattrax.app/services/api/me/tenants")));
    expect(response.status).toBe(401);
    expect(response.body).toMatchObject({ _tag: "Unauthorized", code: "unauthorized" });
  });

  it("refuses tenant billing without a session", async () => {
    const billing = await json(
      await handle(new Request(`https://mattrax.app/services/api/tenants/sha256:${"a".repeat(64)}/tnt_01ARZ3NDEKTSV4RRFFQ69G5FAV/billing`, { method: "POST", headers: { origin: "https://mattrax.app" } })),
    );
    expect(billing.status).toBe(401);
  });

  it("refuses a tenant grant from another origin before reading the session", async () => {
    const response = await json(
      await handle(
        new Request("https://mattrax.app/services/api/tenant-grants", {
          method: "POST",
          headers: { "content-type": "application/json", origin: "https://evil.example.com" },
          body: JSON.stringify({ server_key: `sha256:${"a".repeat(64)}`, tenant_id: "tnt_01ARZ3NDEKTSV4RRFFQ69G5FAV" }),
        }),
      ),
    );
    expect(response.status).toBe(401);
    expect(response.body).toMatchObject({ code: "cross_origin" });
  });

  it("lists active sessions after the session is no longer fresh", async () => {
    const { auth, db } = build();
    const userId = "usr_ada";
    const token = "session-token";
    const now = "2026-01-01T00:00:00.000Z";
    db.prepare("INSERT INTO user (id, name, email, emailVerified, createdAt, updatedAt) VALUES (?, ?, ?, ?, ?, ?)").run(
      userId,
      "Ada",
      "ada@example.com",
      1,
      now,
      now,
    );
    db.prepare(
      "INSERT INTO session (id, expiresAt, token, createdAt, updatedAt, ipAddress, userAgent, userId) VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
    ).run("ses_ada", "2099-01-01T00:00:00.000Z", token, "2020-01-01T00:00:00.000Z", now, null, "Browser", userId);
    const { authCookies } = await auth.$context;
    const signature = createHmac("sha256", SECRET).update(token).digest("base64");
    const cookie = `${authCookies.sessionToken.name}=${encodeURIComponent(`${token}.${signature}`)}`;
    const response = await auth.handler(
      new Request("https://mattrax.app/services/auth/list-sessions", { headers: { cookie } }),
    );
    expect(response.status).toBe(200);
    expect(await response.json()).toMatchObject([{ token, userAgent: "Browser" }]);
  });
});
