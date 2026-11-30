import { createHmac } from "node:crypto";
import { Effect, Exit, ManagedRuntime, Schema } from "effect";
import { eq } from "drizzle-orm";
import { describe, expect, it } from "vitest";
import { Db } from "./db.ts";
import { ServicesNoRowsChanged } from "./db.ts";
import { processStripeWebhook } from "./billingWebhook.ts";
import { servicesSchema } from "./schema.ts";
import { makeMockD1 } from "./d1Mock.ts";
import { servicesMigrationStatements } from "./testing.ts";

const webhookSecret = "whsec_d1_mock";
const devicePrice = "price_device";
const now = new Date("2026-01-01T00:00:00.000Z");

const subscription = (overrides: Schema.JsonObject = {}) => ({
  id: "sub_1",
  object: "subscription",
  customer: "cus_1",
  status: "active",
  metadata: { organizationId: "org-1", plan: "device" },
  cancel_at_period_end: false,
  items: { data: [{ price: { id: devicePrice } }] },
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

const signed = (value: unknown) => {
  const payload = JSON.stringify(value);
  const timestamp = Math.floor(Date.now() / 1000);
  const digest = createHmac("sha256", webhookSecret)
    .update(`${timestamp}.${payload}`)
    .digest("hex");

  return { payload, signature: `t=${timestamp},v1=${digest}` };
};

const makeFixture = async () => {
  const mock = makeMockD1();

  for (const statement of servicesMigrationStatements) await mock.d1.prepare(statement).run();

  const runtime = ManagedRuntime.make(Db.layerFromD1(mock.d1));
  const db = await runtime.runPromise(Db);

  const deliver = (
    id: string,
    type: string,
    object: unknown,
    overrides: Partial<Parameters<typeof processStripeWebhook>[0]> = {},
  ) => {
    const { payload, signature } = signed(event(id, type, object));

    return Effect.runPromise(
      processStripeWebhook({
        db,
        payload,
        signature,
        webhookSecret,
        deviceMonthlyPriceId: devicePrice,
        now,
        ...overrides,
      }),
    );
  };

  return {
    db,
    deliver,
    runtime,
    async dispose() {
      await runtime.dispose();
      mock.close();
    },
  };
};

describe("Stripe webhook through the D1 batch adapter", () => {
  it("increments entitlement revisions atomically", async () => {
    const fixture = await makeFixture();

    try {
      await fixture.deliver("evt_created", "customer.subscription.created", subscription());
      await fixture.deliver(
        "evt_updated",
        "customer.subscription.updated",
        subscription({ status: "past_due" }),
      );

      const [row] = await fixture.runtime.runPromise(
        fixture.db.select().from(servicesSchema.subscription),
      );

      expect(row).toMatchObject({ entitlementRevision: 2, status: "past_due" });
    } finally {
      await fixture.dispose();
    }
  });

  it("does not resurrect a subscription canceled by a concurrent event", async () => {
    const fixture = await makeFixture();

    try {
      await fixture.deliver("evt_created", "customer.subscription.created", subscription());

      const settle = <T>(promise: Promise<T>) =>
        promise.then(
          (value) => ({ status: "fulfilled" as const, value }),
          (error: unknown) => ({ status: "rejected" as const, error }),
        );

      const [updateResult, deleteResult] = await Promise.all([
        settle(fixture.deliver("evt_update", "customer.subscription.updated", subscription())),
        settle(
          fixture.deliver(
            "evt_delete",
            "customer.subscription.deleted",
            subscription({ status: "canceled" }),
          ),
        ),
      ]);

      expect(deleteResult.status).toBe("fulfilled");

      if (updateResult.status === "rejected")
        expect(updateResult.error).toMatchObject({ _tag: "BillingWebhookError", statusCode: 500 });

      const [row] = await fixture.runtime.runPromise(
        fixture.db.select().from(servicesSchema.subscription),
      );

      expect(row?.status).toBe("canceled");
      expect(row?.entitlementRevision).toBeGreaterThanOrEqual(1);

      // The losing update either committed (then this is a duplicate) or was
      // compensated; Stripe's retry must be a 200 either way.
      await expect(
        fixture.deliver("evt_update", "customer.subscription.updated", subscription()),
      ).resolves.toMatchObject(
        updateResult.status === "rejected" ? { tenantId: "org-1" } : { duplicate: true },
      );
    } finally {
      await fixture.dispose();
    }
  });

  it("surfaces a zero-row conditional update as ServicesNoRowsChanged", async () => {
    const fixture = await makeFixture();

    try {
      const failure = await fixture.runtime.runPromise(
        Effect.exit(
          fixture.db.transaction((tx) =>
            Effect.gen(function* () {
              yield* tx
                .update(servicesSchema.subscription)
                .set({ status: "active" })
                .where(eq(servicesSchema.subscription.id, "missing"))
                .returning({ id: servicesSchema.subscription.id });
            }),
          ),
        ),
      );

      expect(Exit.isFailure(failure)).toBe(true);
      if (Exit.isFailure(failure)) expect(String(failure.cause)).toContain("ServicesNoRowsChanged");
      expect(ServicesNoRowsChanged).toBeDefined();
    } finally {
      await fixture.dispose();
    }
  });

  it("replays onApplied for a duplicate delivery", async () => {
    const fixture = await makeFixture();
    let applied = 0;

    try {
      await expect(
        fixture.deliver("evt_duplicate", "customer.subscription.created", subscription(), {
          onApplied: () => Effect.fail(new Error("cloud unavailable")),
        }),
      ).rejects.toBeDefined();

      await expect(
        fixture.deliver("evt_duplicate", "customer.subscription.created", subscription(), {
          onApplied: () =>
            Effect.sync(() => {
              applied += 1;
            }),
        }),
      ).resolves.toEqual({ duplicate: true });

      expect(applied).toBe(1);
    } finally {
      await fixture.dispose();
    }
  });

  it("inserts a fresh tenant once for a Checkout session", async () => {
    const fixture = await makeFixture();

    try {
      await fixture.deliver("evt_checkout", "checkout.session.completed", {
        id: "cs_1",
        object: "checkout.session",
        mode: "subscription",
        payment_status: "paid",
        customer: "cus_new",
        subscription: "sub_new",
        client_reference_id: "org-new",
        metadata: { organizationId: "org-new", plan: "device" },
      });

      const tenants = await fixture.runtime.runPromise(
        fixture.db.select().from(servicesSchema.tenant),
      );
      const subscriptions = await fixture.runtime.runPromise(
        fixture.db.select().from(servicesSchema.subscription),
      );

      expect(tenants).toHaveLength(1);
      expect(tenants[0]).toMatchObject({ id: "org-new" });
      expect(subscriptions).toHaveLength(1);
    } finally {
      await fixture.dispose();
    }
  });

  it("ignores a late update for an already-canceled subscription", async () => {
    const fixture = await makeFixture();

    try {
      await fixture.runtime.runPromise(
        fixture.db.insert(servicesSchema.tenant).values({
          id: "org-1",
          name: "Acme",
          stripeCustomerId: "cus_1",
          createdAt: now,
          updatedAt: now,
        }),
      );
      await fixture.runtime.runPromise(
        fixture.db.insert(servicesSchema.subscription).values({
          id: "local-sub",
          plan: "device",
          tenantId: "org-1",
          stripeCustomerId: "cus_1",
          stripeSubscriptionId: "sub_1",
          status: "canceled",
          entitlementRevision: 3,
          cancelAtPeriodEnd: false,
          createdAt: now,
          updatedAt: now,
        }),
      );

      const result = await fixture.deliver(
        "evt_late",
        "customer.subscription.updated",
        subscription(),
      );

      const [row] = await fixture.runtime.runPromise(
        fixture.db.select().from(servicesSchema.subscription),
      );

      expect(result).toEqual({ tenantId: "org-1" });
      expect(row).toMatchObject({ status: "canceled", entitlementRevision: 3 });
    } finally {
      await fixture.dispose();
    }
  });
});
