import { createHmac } from "node:crypto";
import { Effect, Schema } from "effect";
import { sql } from "drizzle-orm";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { processStripeWebhook } from "./billingWebhook.ts";
import { makeStripeBillingService } from "./billingService.ts";
import { makeServicesTestDatabase } from "./testing.ts";
import type { ServicesTestDatabase } from "./testing.ts";

const webhookSecret = "whsec_sqlite_test";
const devicePrice = "price_device";
const now = new Date("2026-01-01T00:00:00.000Z");
const periodStart = 1_767_225_600;
const periodEnd = 1_769_817_600;

const subscription = (overrides: Schema.JsonObject = {}) => ({
  id: "sub_1",
  object: "subscription",
  customer: "cus_1",
  status: "active",
  metadata: { organizationId: "org-1", plan: "device" },
  cancel_at_period_end: false,
  items: {
    data: [
      {
        price: { id: devicePrice },
        current_period_start: periodStart,
        current_period_end: periodEnd,
      },
    ],
  },
  ...overrides,
});

const event = (id: string, type: string, object: unknown) => ({
  id,
  object: "event",
  api_version: "2026-01-01",
  created: Math.floor(Date.now() / 1000),
  type,
  data: { object },
});

const signed = (value: unknown, secret = webhookSecret) => {
  const payload = JSON.stringify(value);
  const timestamp = Math.floor(Date.now() / 1000);
  const digest = createHmac("sha256", secret).update(`${timestamp}.${payload}`).digest("hex");

  return { payload, signature: `t=${timestamp},v1=${digest}` };
};

const deliver = (
  fixture: ServicesTestDatabase,
  payload: string,
  signature: string,
  overrides: Partial<Parameters<typeof processStripeWebhook>[0]> = {},
) =>
  Effect.runPromise(
    processStripeWebhook({
      db: fixture.db,
      payload,
      signature,
      webhookSecret,
      deviceMonthlyPriceId: devicePrice,
      now,
      ...overrides,
    }),
  );

const deliverEvent = async (
  fixture: ServicesTestDatabase,
  type: string,
  object: unknown,
  overrides: Partial<Parameters<typeof processStripeWebhook>[0]> = {},
) => {
  const { payload, signature } = signed(event(`evt_${type.replaceAll(".", "_")}`, type, object));

  return deliver(fixture, payload, signature, overrides);
};

describe("Stripe webhook on SQLite/D1", () => {
  let fixture: ServicesTestDatabase;

  beforeEach(async () => {
    fixture = await makeServicesTestDatabase();
  });

  afterEach(async () => {
    await fixture.dispose();
  });

  it("stores a subscription and round-trips millisecond timestamps", async () => {
    await deliverEvent(fixture, "customer.subscription.created", subscription());

    const row = await fixture.get<{
      plan: string;
      status: string;
      entitlement_revision: number;
      period_end: number;
      cancel_at_period_end: number;
    }>(sql`SELECT plan, status, entitlement_revision, period_end, cancel_at_period_end
      FROM services_subscription WHERE tenant_id = 'org-1'`);

    expect(row).toMatchObject({
      plan: "device",
      status: "active",
      entitlement_revision: 1,
      cancel_at_period_end: 0,
    });
    expect(row?.period_end).toBe(periodEnd * 1_000);
  });

  it("claims an event exactly once and treats a redelivery as a duplicate", async () => {
    const payload = JSON.stringify(
      event("evt_duplicate", "customer.subscription.created", subscription()),
    );
    const { signature } = signed(
      event("evt_duplicate", "customer.subscription.created", subscription()),
    );

    await expect(deliver(fixture, payload, signature)).resolves.toMatchObject({
      tenantId: "org-1",
    });
    await expect(deliver(fixture, payload, signature)).resolves.toEqual({ duplicate: true });

    const ledger = await fixture.get<{ count: number }>(
      sql`SELECT COUNT(*) AS count FROM services_stripe_event`,
    );
    const subscriptions = await fixture.get<{ count: number }>(
      sql`SELECT COUNT(*) AS count FROM services_subscription`,
    );

    expect(ledger?.count).toBe(1);
    expect(subscriptions?.count).toBe(1);
  });

  it("increments the entitlement revision on every applied mutation", async () => {
    await deliverEvent(fixture, "customer.subscription.created", subscription());
    await deliverEvent(
      fixture,
      "customer.subscription.updated",
      subscription({ status: "past_due" }),
    );

    const row = await fixture.get<{ status: string; entitlement_revision: number }>(
      sql`SELECT status, entitlement_revision FROM services_subscription WHERE tenant_id = 'org-1'`,
    );

    expect(row).toEqual({ status: "past_due", entitlement_revision: 2 });
  });

  it("rolls the ledger marker back when applying the event fails", async () => {
    const invalid = {
      id: "in_unknown",
      object: "invoice",
      customer: "cus_unknown",
      subscription: "sub_unknown",
      status: "paid",
    };

    await expect(deliverEvent(fixture, "invoice.paid", invalid)).rejects.toMatchObject({
      _tag: "BillingWebhookError",
    });

    const ledger = await fixture.get<{ count: number }>(
      sql`SELECT COUNT(*) AS count FROM services_stripe_event`,
    );

    expect(ledger?.count).toBe(0);
  });

  it("does not reactivate a canceled deployment licence from a late invoice", async () => {
    await fixture.run(
      sql`INSERT INTO services_deployment_license
        (id, name, license_key_hash, license_key_prefix, stripe_customer_id, plan,
         status, device_count, tenant_count, cancel_at_period_end, created_at, updated_at)
        VALUES ('lic-1', 'Acme', 'hash', 'mtx_lic_', 'cus_lic',
          'device', 'canceled', 1, 1, 0, ${now.getTime()}, ${now.getTime()})`,
    );

    await deliverEvent(fixture, "invoice.paid", {
      id: "in_license",
      object: "invoice",
      customer: "cus_lic",
      status: "paid",
    });

    const row = await fixture.get<{ status: string }>(
      sql`SELECT status FROM services_deployment_license WHERE id = 'lic-1'`,
    );

    expect(row?.status).toBe("canceled");
  });

  it("upserts tenant usage by tenant id", async () => {
    const billing = makeStripeBillingService({ db: fixture.db, origin: "https://mattrax.app" });

    await Effect.runPromise(
      billing.reportUsage({
        organizationId: "org-usage",
        deviceCount: 4,
        devicesUsed: 3,
        tenantCount: 1,
      }),
    );
    await Effect.runPromise(
      billing.reportUsage({
        organizationId: "org-usage",
        deviceCount: 7,
        devicesUsed: 6,
        tenantCount: 1,
      }),
    );

    const rows = await fixture.all<{
      tenant_id: string;
      billable_devices: number;
      devices_used: number;
    }>(sql`SELECT tenant_id, billable_devices, devices_used FROM services_tenant_usage`);

    expect(rows).toEqual([{ tenant_id: "org-usage", billable_devices: 7, devices_used: 6 }]);
  });
});
