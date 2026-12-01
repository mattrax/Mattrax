import { createHmac } from "node:crypto";
import { Effect, Layer, ManagedRuntime } from "effect";
import { MysqlClient } from "@effect/sql-mysql2";
import { HttpRouter } from "effect/http";
import { sql } from "drizzle-orm";
import type { RowDataPacket } from "mysql2/promise";
import { afterAll, beforeAll, beforeEach, describe, expect, it } from "vitest";
import { Db } from "@mattrax/enterprise-core";
import {
  BillingWebhookError,
  makeEntitlementSync,
  processStripeWebhook,
  reconcileEntitlements,
  tenantEntitlement,
} from "@mattrax/enterprise-billing";
import { makeServicesTestDatabase } from "@mattrax/enterprise-billing/testing";
import type { ServicesTestDatabase } from "@mattrax/enterprise-billing/testing";
import { applyBillingEntitlement, billingEntitlementRoutes } from "../src/billingEntitlement.ts";
import { effectMysqlOptions, startMysqlFixture } from "./mysql.ts";
import type { MysqlFixture } from "./mysql.ts";

const webhookSecret = "whsec_disposable_mysql";
const token = "services-disposable-token";
const now = new Date("2026-01-01T00:00:00.000Z");

const subscription = (id: string, status = "active") => ({
  id,
  object: "subscription",
  customer: "cus_1",
  status,
  metadata: { organizationId: "org-1", plan: "device" },
  cancel_at_period_end: false,
  items: { data: [{ price: { id: "price_device" } }] },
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

const deliver = (db: any, id: string, type: string, object: unknown) => {
  const { payload, signature } = signed(event(id, type, object));

  return Effect.runPromise(
    processStripeWebhook({
      db,
      payload,
      signature,
      webhookSecret,
      deviceMonthlyPriceId: "price_device",
      now,
    }),
  );
};

describe.skipIf(!process.env.TEST_MYSQL_URL)("billing races on disposable MySQL", () => {
  let fixture: MysqlFixture;
  let runtime: ManagedRuntime.ManagedRuntime<Db, never>;
  let services: ServicesTestDatabase;

  beforeAll(async () => {
    fixture = (await startMysqlFixture())!;
    services = await makeServicesTestDatabase();
    const database = MysqlClient.layer(effectMysqlOptions(fixture.connection));
    runtime = ManagedRuntime.make(Db.layer.pipe(Layer.provide(database), Layer.orDie));
  });

  beforeEach(async () => {
    await fixture.query("DELETE FROM organization");
    await services.clear();
  });

  afterAll(async () => {
    await services?.dispose();
    await runtime?.dispose();
    await fixture?.dispose();
  });

  const seedSubscription = async (
    stripeSubscriptionId = "sub_1",
    status = "active",
    revision = 0,
  ) => {
    await services.run(
      sql`INSERT INTO services_tenant (id, name, stripe_customer_id, created_at, updated_at)
        VALUES ('org-1', 'Acme', 'cus_1', ${now.getTime()}, ${now.getTime()})`,
    );
    await services.run(
      sql`INSERT INTO services_subscription
        (id, plan, tenant_id, stripe_customer_id, stripe_subscription_id, status,
         entitlement_revision, cancel_at_period_end, created_at, updated_at)
        VALUES ('local-sub', 'device', 'org-1', 'cus_1', ${stripeSubscriptionId}, ${status},
          ${revision}, 0, ${now.getTime()}, ${now.getTime()})`,
    );
  };

  it("uses affected rows to reject delayed and equal entitlement revisions", async () => {
    const db = await runtime.runPromise(Db);
    await fixture.query(
      "INSERT INTO organization (id, billing_plan, billing_status, billing_entitlement_revision, updated_at) VALUES (?, ?, ?, ?, ?)",
      ["org-1", "device", "active", 2, now],
    );

    const newer = await runtime.runPromise(
      applyBillingEntitlement(db, {
        organizationId: "org-1",
        plan: "device",
        status: "canceled",
        revision: 3,
      }),
    );
    const stale = await runtime.runPromise(
      applyBillingEntitlement(db, {
        organizationId: "org-1",
        plan: "device",
        status: "active",
        revision: 1,
      }),
    );
    const equal = await runtime.runPromise(
      applyBillingEntitlement(db, {
        organizationId: "org-1",
        plan: "device",
        status: "active",
        revision: 3,
      }),
    );

    const handler = HttpRouter.toWebHandler(
      billingEntitlementRoutes({ token }).pipe(Layer.provideMerge(Layer.succeed(Db, db))),
    ).handler;
    const post = (revision: number, status: string) =>
      handler(
        new Request("http://localhost/api/internal/billing/entitlement", {
          method: "POST",
          headers: { authorization: `Bearer ${token}`, "content-type": "application/json" },
          body: JSON.stringify({ organizationId: "org-1", plan: "device", status, revision }),
        }),
      );

    const [afterNewer] = await fixture.query<RowDataPacket[]>(
      "SELECT billing_status, billing_entitlement_revision, updated_at FROM organization WHERE id = ?",
      ["org-1"],
    );
    expect((await post(1, "active")).status).toBe(204);
    expect((await post(3, "active")).status).toBe(204);
    const [afterStale] = await fixture.query<RowDataPacket[]>(
      "SELECT billing_status, billing_entitlement_revision, updated_at FROM organization WHERE id = ?",
      ["org-1"],
    );

    expect([newer.affectedRows, stale.affectedRows, equal.affectedRows]).toEqual([1, 0, 0]);
    expect(afterStale).toMatchObject({
      billing_status: "canceled",
      billing_entitlement_revision: 3,
    });
    expect(new Date(afterStale.updated_at).getTime()).toBe(
      new Date(afterNewer.updated_at).getTime(),
    );
  });

  it("cannot restore paid state when stale and canceled pushes overlap", async () => {
    const db = await runtime.runPromise(Db);
    await fixture.query(
      "INSERT INTO organization (id, billing_plan, billing_status, billing_entitlement_revision, updated_at) VALUES (?, ?, ?, ?, ?)",
      ["org-1", "device", "active", 4, now],
    );
    const handler = HttpRouter.toWebHandler(
      billingEntitlementRoutes({ token }).pipe(Layer.provideMerge(Layer.succeed(Db, db))),
    ).handler;
    const post = (revision: number, status: string) =>
      handler(
        new Request("http://localhost/api/internal/billing/entitlement", {
          method: "POST",
          headers: { authorization: `Bearer ${token}`, "content-type": "application/json" },
          body: JSON.stringify({ organizationId: "org-1", plan: "device", status, revision }),
        }),
      );

    await Promise.all([post(4, "active"), post(5, "canceled")]);

    const [row] = await fixture.query<RowDataPacket[]>(
      "SELECT billing_status, billing_entitlement_revision FROM organization WHERE id = ?",
      ["org-1"],
    );
    expect(row).toMatchObject({ billing_status: "canceled", billing_entitlement_revision: 5 });
  });

  it("reconciles a committed revision-0 old-service mutation before duplicate replay can repair it", async () => {
    const servicesDb = services.db;
    const cloudDb = await runtime.runPromise(Db);
    await seedSubscription("sub_1", "active", 0);
    await services.run(
      sql`INSERT INTO services_stripe_event (id, type, tenant_id, license_id, received_at)
        VALUES ('evt_old_service', 'customer.subscription.deleted', 'org-1', NULL, ${now.getTime()})`,
    );
    // Simulate the mutation committed by an old services instance during the
    // transition: it changes state but knows nothing about revisions.
    await services.run(
      sql`UPDATE services_subscription SET status = 'canceled', updated_at = ${now.getTime()}
        WHERE tenant_id = 'org-1'`,
    );
    await fixture.query(
      "INSERT INTO organization (id, billing_plan, billing_status, billing_entitlement_revision, updated_at) VALUES (?, ?, ?, ?, ?)",
      ["org-1", "device", "active", 0, now],
    );

    const receive = HttpRouter.toWebHandler(
      billingEntitlementRoutes({ token }).pipe(Layer.provideMerge(Layer.succeed(Db, cloudDb))),
    ).handler;
    const pushed: Array<{ revision: number; status: string | null }> = [];
    const sync = makeEntitlementSync({
      url: "https://cloud.example.com",
      token,
      fetch: async (input, init) => {
        const request = new Request(input, init);
        pushed.push((await request.clone().json()) as { revision: number; status: string | null });
        return receive(request);
      },
    });
    const replay = () => {
      const { payload, signature } = signed(
        event(
          "evt_old_service",
          "customer.subscription.deleted",
          subscription("sub_1", "canceled"),
        ),
      );

      return Effect.runPromise(
        processStripeWebhook({
          db: servicesDb,
          payload,
          signature,
          webhookSecret,
          deviceMonthlyPriceId: "price_device",
          now,
          onApplied: (result, db) =>
            Effect.gen(function* () {
              if (!result.tenantId) return;
              const entitlement = yield* tenantEntitlement(db, result.tenantId);
              if (entitlement) yield* sync({ organizationId: result.tenantId, ...entitlement });
            }),
        }),
      );
    };

    // A duplicate alone cannot repair the old mutation: it would resend
    // revision 0, which the shared wire contract rejects before any request
    // leaves the process.
    await expect(replay()).rejects.toMatchObject({
      _tag: "BillingWebhookError",
      statusCode: 500,
      message: "Webhook processing failed",
    });
    expect(pushed).toEqual([]);
    let [cloud] = await fixture.query<RowDataPacket[]>(
      "SELECT billing_status, billing_entitlement_revision, updated_at FROM organization WHERE id = ?",
      ["org-1"],
    );
    expect(cloud).toMatchObject({ billing_status: "active", billing_entitlement_revision: 0 });

    await expect(runtime.runPromise(reconcileEntitlements(servicesDb, sync))).resolves.toEqual({
      tenants: 1,
      promoted: 1,
    });
    expect(pushed.at(-1)).toMatchObject({ revision: 1, status: "canceled" });
    [cloud] = await fixture.query<RowDataPacket[]>(
      "SELECT billing_status, billing_entitlement_revision, updated_at FROM organization WHERE id = ?",
      ["org-1"],
    );
    expect(cloud).toMatchObject({ billing_status: "canceled", billing_entitlement_revision: 1 });
    const reconciledAt = new Date(cloud.updated_at).getTime();

    // Once promoted, normal duplicate replay sends revision 1 and is a safe
    // no-op at the receiver. Rerunning reconciliation is retry-safe as well.
    await expect(replay()).resolves.toEqual({ duplicate: true });
    await expect(runtime.runPromise(reconcileEntitlements(servicesDb, sync))).resolves.toEqual({
      tenants: 1,
      promoted: 0,
    });
    expect(pushed.slice(-2)).toMatchObject([
      { revision: 1, status: "canceled" },
      { revision: 1, status: "canceled" },
    ]);
    [cloud] = await fixture.query<RowDataPacket[]>(
      "SELECT billing_status, billing_entitlement_revision, updated_at FROM organization WHERE id = ?",
      ["org-1"],
    );
    expect(cloud).toMatchObject({ billing_status: "canceled", billing_entitlement_revision: 1 });
    expect(new Date(cloud.updated_at).getTime()).toBe(reconciledAt);
  });

  it("applies both concurrent updates and records both events", async () => {
    const db = services.db;
    await seedSubscription();

    // The Node SQLite harness shares one connection, so the driver serializes
    // these transactions. This proves both deliveries apply and the ledger
    // records each event; it is not a multi-writer atomicity proof.
    await Promise.all([
      deliver(
        db,
        "evt_concurrent_update",
        "customer.subscription.updated",
        subscription("sub_1", "active"),
      ),
      deliver(
        db,
        "evt_concurrent_past_due",
        "customer.subscription.updated",
        subscription("sub_1", "past_due"),
      ),
    ]);

    const row = await services.get<{ status: string; entitlement_revision: number }>(
      sql`SELECT status, entitlement_revision FROM services_subscription WHERE tenant_id = 'org-1'`,
    );
    const ledger = await services.get<{ count: number }>(
      sql`SELECT COUNT(*) AS count FROM services_stripe_event`,
    );
    expect(row?.entitlement_revision).toBe(2);
    expect(["active", "past_due"]).toContain(row?.status);
    expect(ledger?.count).toBe(2);
  });

  it("does not resurrect a canceled subscription when an update races a delete", async () => {
    const db = services.db;
    await seedSubscription();

    const outcomes = await Promise.allSettled([
      deliver(db, "evt_concurrent_update", "customer.subscription.updated", subscription("sub_1")),
      deliver(
        db,
        "evt_concurrent_delete",
        "customer.subscription.deleted",
        subscription("sub_1", "canceled"),
      ),
    ]);
    const updateOutcome = outcomes[0];
    const deleteOutcome = outcomes[1];

    if (!updateOutcome || !deleteOutcome) throw new Error("expected two delivery outcomes");

    const row = await services.get<{ status: string; entitlement_revision: number }>(
      sql`SELECT status, entitlement_revision FROM services_subscription WHERE tenant_id = 'org-1'`,
    );
    const ledger = await services.get<{ count: number }>(
      sql`SELECT COUNT(*) AS count FROM services_stripe_event`,
    );
    // Deletion is terminal. If it commits before the update's SELECT, the
    // update is a deliberate no-op and the revision stays 1. If it commits
    // between that SELECT and the guarded UPDATE, the update rejects. If the
    // update commits first, both apply and the revision reaches 2. Every order
    // must end canceled, and the ledger records exactly the deliveries that
    // committed.
    expect(deleteOutcome.status).toBe("fulfilled");
    if (updateOutcome.status === "rejected")
      expect(updateOutcome.reason).toMatchObject({ _tag: "BillingWebhookError" });

    expect(row?.status).toBe("canceled");
    expect([1, 2]).toContain(row?.entitlement_revision);
    expect(ledger?.count).toBe(
      [updateOutcome, deleteOutcome].filter((outcome) => outcome.status === "fulfilled").length,
    );
  });

  it("rejects stale subscription identities and permits only validated Checkout replacement", async () => {
    const db = services.db;
    await seedSubscription("sub_current", "unpaid", 3);

    await expect(
      deliver(db, "evt_stale_invoice", "invoice.paid", {
        id: "in_stale",
        object: "invoice",
        customer: "cus_1",
        subscription: "sub_replaced",
        status: "paid",
      }),
    ).rejects.toMatchObject({ _tag: "BillingWebhookError", statusCode: 400 });
    let row = await services.get<{
      stripe_subscription_id: string;
      status: string;
      entitlement_revision: number;
    }>(
      sql`SELECT stripe_subscription_id, status, entitlement_revision
        FROM services_subscription WHERE tenant_id = 'org-1'`,
    );
    expect(row).toMatchObject({
      stripe_subscription_id: "sub_current",
      status: "unpaid",
      entitlement_revision: 3,
    });

    await deliver(db, "evt_checkout_replacement", "checkout.session.completed", {
      id: "cs_replacement",
      object: "checkout.session",
      mode: "subscription",
      payment_status: "paid",
      customer: "cus_1",
      subscription: "sub_new",
      client_reference_id: "org-1",
      metadata: { organizationId: "org-1", plan: "device" },
    });
    row = await services.get<{
      stripe_subscription_id: string;
      status: string;
      entitlement_revision: number;
    }>(
      sql`SELECT stripe_subscription_id, status, entitlement_revision
        FROM services_subscription WHERE tenant_id = 'org-1'`,
    );
    expect(row).toMatchObject({
      stripe_subscription_id: "sub_new",
      status: "active",
      entitlement_revision: 4,
    });

    await expect(
      deliver(
        db,
        "evt_stale_subscription",
        "customer.subscription.updated",
        subscription("sub_current"),
      ),
    ).rejects.toBeInstanceOf(BillingWebhookError);
    row = await services.get<{
      stripe_subscription_id: string;
      status: string;
      entitlement_revision: number;
    }>(
      sql`SELECT stripe_subscription_id, status, entitlement_revision
        FROM services_subscription WHERE tenant_id = 'org-1'`,
    );
    expect(row).toMatchObject({
      stripe_subscription_id: "sub_new",
      status: "active",
      entitlement_revision: 4,
    });
  });
});
