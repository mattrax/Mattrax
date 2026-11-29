import { Context, Effect, Layer } from "effect";
import { HttpRouter } from "effect/http";
import { describe, expect, it } from "vitest";
import { Db } from "./db.ts";
import { hostedBillingRoutes } from "./hostedBillingRoutes.ts";

const token = "services-token";

/**
 * The usage route only writes the usage row: the Stripe client is optional and
 * the tenant table is untouched. A tiny insert chain is enough to exercise the
 * decode and the count defaulting.
 */
const fakeDb = {
  insert: () => ({ values: () => ({ onDuplicateKeyUpdate: () => Effect.void }) }),
};

const handler = HttpRouter.toWebHandler(
  hostedBillingRoutes({ token }).pipe(
    Layer.provideMerge(Layer.succeed(Db, fakeDb as never)),
  ),
).handler;

const emptyContext = Context.makeUnsafe<unknown>(new Map());

const post = (path: string, body: unknown, authorization = `Bearer ${token}`) =>
  handler(
    new Request(`https://services.test${path}`, {
      method: "POST",
      headers: { authorization, "content-type": "application/json" },
      body: JSON.stringify(body),
    }),
    emptyContext,
  );

describe("hosted billing usage route", () => {
  it("rejects a usage report without an organization", async () => {
    const response = await post("/v1/billing/hosted/usage", {
      deviceCount: 4,
      tenantCount: 2,
    });

    expect(response.status).toBe(400);
  });

  it("accepts a usage report that omits the derived device count", async () => {
    const response = await post("/v1/billing/hosted/usage", {
      organizationId: "org-1",
      deviceCount: 4,
      tenantCount: 2,
    });

    expect(response.status).toBe(200);
    await expect(response.json()).resolves.toEqual({ status: "ok" });
  });

  it("requires the services token", async () => {
    const response = await post(
      "/v1/billing/hosted/usage",
      { organizationId: "org-1", deviceCount: 4, tenantCount: 2 },
      "Bearer wrong",
    );

    expect(response.status).toBe(401);
  });
});
