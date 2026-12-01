import { createHmac } from "node:crypto";
import { Layer } from "effect";
import { sql } from "drizzle-orm";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { ServicesDbService } from "@mattrax/enterprise-billing";
import { makeServicesTestDatabase } from "@mattrax/enterprise-billing/testing";
import type { ServicesTestDatabase } from "@mattrax/enterprise-billing/testing";
import { createServicesHandler } from "./app.ts";

const webhookSecret = "whsec_worker_test";

const event = (id: string, object: unknown) => ({
  id,
  object: "event",
  api_version: "2026-01-01",
  created: Math.floor(Date.now() / 1000),
  type: "customer.subscription.created",
  data: { object },
});

const subscription = {
  id: "sub_1",
  object: "subscription",
  customer: "cus_1",
  status: "active",
  metadata: { organizationId: "org-1", plan: "device" },
  cancel_at_period_end: false,
  items: { data: [{ price: { id: "price_device" } }] },
};

const signatureFor = (payload: string) => {
  const timestamp = Math.floor(Date.now() / 1000);
  const digest = createHmac("sha256", webhookSecret)
    .update(`${timestamp}.${payload}`)
    .digest("hex");

  return `t=${timestamp},v1=${digest}`;
};

describe("services Worker app", () => {
  let fixture: ServicesTestDatabase;
  let handler: (request: Request) => Promise<Response>;

  beforeEach(async () => {
    fixture = await makeServicesTestDatabase();
    handler = createServicesHandler({
      dbLayer: Layer.succeed(ServicesDbService, fixture.db),
      deviceMonthlyPriceId: "price_device",
      webhookSecret,
      servicesToken: "services-token",
      postHogProxy: { enabled: false },
    }).handler;
  });

  afterEach(async () => {
    await fixture.dispose();
  });

  it("reports health without an APNs binding", async () => {
    const response = await handler(new Request("https://services.test/health"));

    expect(response.status).toBe(200);
    await expect(response.json()).resolves.toMatchObject({
      status: "ok",
      role: "worker",
      billing: false,
      licenseBilling: false,
      ingest: false,
    });
  });

  it("checks the D1 schema through /health/db", async () => {
    const response = await handler(new Request("https://services.test/health/db"));

    expect(response.status).toBe(200);
    await expect(response.json()).resolves.toEqual({ status: "ok", licenses: 0 });
  });

  it("applies a signed Stripe webhook against D1-shaped SQLite", async () => {
    const payload = JSON.stringify(event("evt_worker", subscription));
    const response = await handler(
      new Request("https://services.test/api/v1/billing/webhook", {
        method: "POST",
        headers: { "content-type": "application/json", "stripe-signature": signatureFor(payload) },
        body: payload,
      }),
    );

    expect(response.status).toBe(200);
    await expect(response.json()).resolves.toEqual({ received: true });

    const row = await fixture.get<{ tenant_id: string; entitlement_revision: number }>(
      sql`SELECT tenant_id, entitlement_revision FROM services_subscription`,
    );
    expect(row).toEqual({ tenant_id: "org-1", entitlement_revision: 1 });
  });

  it("pushes the committed entitlement after a webhook", async () => {
    const pushed: unknown[] = [];
    const handlerWithSync = createServicesHandler({
      dbLayer: Layer.succeed(ServicesDbService, fixture.db),
      deviceMonthlyPriceId: "price_device",
      webhookSecret,
      servicesToken: "services-token",
      cloudUrl: "https://cloud.test",
      fetch: async (input, init) => {
        pushed.push(await new Request(input, init).json());

        return new Response(null, { status: 204 });
      },
      postHogProxy: { enabled: false },
    }).handler;

    const payload = JSON.stringify(event("evt_sync", subscription));
    const response = await handlerWithSync(
      new Request("https://services.test/api/v1/billing/webhook", {
        method: "POST",
        headers: { "content-type": "application/json", "stripe-signature": signatureFor(payload) },
        body: payload,
      }),
    );

    expect(response.status).toBe(200);
    expect(pushed).toEqual([
      {
        organizationId: "org-1",
        plan: "device",
        status: "active",
        revision: 1,
      },
    ]);
  });

  it("refuses a plaintext entitlement destination when composing the Worker", () => {
    expect(() =>
      createServicesHandler({
        dbLayer: Layer.succeed(ServicesDbService, fixture.db),
        servicesToken: "services-token",
        cloudUrl: "http://cloud.test",
        postHogProxy: { enabled: false },
      }),
    ).toThrow(/must be an https URL/);
  });

  it("allows an explicitly-enabled loopback development destination", () => {
    expect(() =>
      createServicesHandler({
        dbLayer: Layer.succeed(ServicesDbService, fixture.db),
        servicesToken: "services-token",
        cloudUrl: "http://localhost:8787",
        allowInsecureCloudUrl: true,
        postHogProxy: { enabled: false },
      }),
    ).not.toThrow();
  });

  it("rejects an unsigned Stripe webhook", async () => {
    const response = await handler(
      new Request("https://services.test/api/v1/billing/webhook", {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: "{}",
      }),
    );

    expect(response.status).toBe(400);
  });

  it("keeps the hosted billing bearer check", async () => {
    const response = await handler(
      new Request("https://services.test/v1/billing/hosted/usage", {
        method: "POST",
        headers: { authorization: "Bearer wrong", "content-type": "application/json" },
        body: "{}",
      }),
    );

    expect(response.status).toBe(401);
  });

  it("reports the PostHog proxy as unavailable when it is not configured", async () => {
    const response = await handler(
      new Request("https://services.test/ingest/batch/", {
        method: "POST",
        body: "{}",
      }),
    );

    expect(response.status).toBe(404);
  });
});
