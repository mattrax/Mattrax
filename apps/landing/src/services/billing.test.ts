import { Effect } from "effect";
import type { Layer } from "effect";
import Stripe from "stripe";
import { describe, expect, it } from "vite-plus/test";
import { FakeStripe } from "../../test/fake-stripe";
import { handleStripeWebhook, limitFor, limitsFor, reportUsage, startBilling } from "./billing";
import { handleServerRequest } from "./server-messages";
import type { RequestOutcome } from "./connections";
import { Connections } from "./connections";
import type { CloudRequest } from "./protocol";
import { migratedDatabase, testConfig, testServices } from "./test-d1";

const HOSTED = `sha256:${"d".repeat(64)}`;
const SELF_HOSTED = `sha256:${"e".repeat(64)}`;
const UNKNOWN = `sha256:${"f".repeat(64)}`;
const TENANT = "tnt_01ARZ3NDEKTSV4RRFFQ69G5FAV";
const OTHER = "tnt_01ARZ3NDEKTSV4RRFFQ69G5FAW";
const ACCOUNT = { id: "usr_ada", name: "Ada", email: "ada@acme.com", emailVerified: true };
const NOW = 1_800_000_000;

type Server = (request: CloudRequest) => RequestOutcome;

const answers =
  (permissions: readonly string[], tenant = TENANT): Server =>
  (request) => {
    if (request.type === "access") return { ok: { tenants: [{ tenant_id: tenant, name: "Acme", permissions: [...permissions] }] } };
    if (request.type === "usage") return { ok: { tenants: [{ tenant_id: TENANT, active_devices: 12 }] } };
    return { ok: {} };
  };
const offline: Server = () => ({ error: { code: "not_connected", message: "The server is not connected." } });
const slow: Server = () => ({ error: { code: "timeout", message: "The server did not answer in time." } });

const setup = (server: Server) => {
  const db = migratedDatabase();
  const fake = new FakeStripe(() => NOW);
  const stripe = new Stripe("sk_test_billing", { httpClient: Stripe.createFetchHttpClient(fake.fetch) });
  const asked: { keyId: string; request: CloudRequest }[] = [];
  let current = server;
  for (const key of [HOSTED, SELF_HOSTED]) {
    db.prepare("INSERT INTO servers (key_id, public_key, origin, last_seen_at, limits_hosted) VALUES (?1, 'public', ?2, 0, ?3)").run(key, key === HOSTED ? "https://manage.mattrax.app" : "https://mdm.acme.com", key === HOSTED ? 1 : 0);
  }
  const connections = Connections.layer((keyId) => ({
    request: async (request) => {
      asked.push({ keyId, request });
      return current(request);
    },
  }));
  const layer = testServices(db, { hostedServerKeys: [HOSTED, UNKNOWN], connections, stripe }) as Layer.Layer<never>;
  const run = <A, E>(effect: Effect.Effect<A, E, unknown>) => Effect.runPromise(Effect.result(effect.pipe(Effect.provide(layer)) as Effect.Effect<A, E, never>));
  const billing = (keyId = HOSTED, tenant = TENANT) => run(startBilling(ACCOUNT, keyId, tenant));
  const deliver = async (index: number) => {
    const event = fake.events[index];
    if (!event) throw new Error(`no event ${index}`);
    const signature = await stripe.webhooks.generateTestHeaderStringAsync({ payload: event.payload, secret: testConfig.stripeWebhookSecret });
    return run(handleStripeWebhook(event.payload, signature));
  };
  const purge = (tenant: string) => run(handleServerRequest(HOSTED, "purged", { tenant_id: tenant }, { reserveApns: Effect.succeed(true), ip: null }));
  const tenant = () =>
    db.prepare("SELECT stripe_customer_id, stripe_subscription_id, subscription_status FROM tenant_billing WHERE server_key = ?1 AND tenant_id = ?2").get(HOSTED, TENANT) as
      | { stripe_customer_id: string; stripe_subscription_id: string | null; subscription_status: string | null }
      | undefined;
  const of = (type: CloudRequest["type"]) => asked.flatMap((entry) => (entry.request.type === type ? [entry.request] : []));
  const limits = () => of("limits").flatMap((request) => (request.type === "limits" ? [limitFor(request.body, TENANT)] : []));
  const versions = () => of("limits").flatMap((request) => (request.type === "limits" ? [request.body.version] : []));
  const storedVersion = () => (db.prepare("SELECT limits_version FROM servers WHERE key_id = ?1").get(HOSTED) as { limits_version: number }).limits_version;
  const subscribe = async () => {
    value(await billing());
    const [session] = [...fake.checkouts.values()];
    return { session, subscription: fake.completeCheckout(session?.id ?? "") };
  };
  return { db, fake, asked, of, run, billing, deliver, purge, tenant, limits, versions, storedVersion, subscribe, answer: (next: Server) => (current = next) };
};

const value = <A, E>(result: { _tag: "Success"; success: A } | { _tag: "Failure"; failure: E }) => {
  if (result._tag !== "Success") throw new Error(`expected success, got ${JSON.stringify(result.failure)}`);
  return result.success;
};

describe("billing permission", () => {
  it("asks the hosted server live for the account's access before anything else", async () => {
    const world = setup(answers(["billing:manage"]));
    value(await world.billing());
    expect(world.asked[0]).toEqual({ keyId: HOSTED, request: { type: "access", body: { account: { sub: "usr_ada", email: "ada@acme.com", email_verified: true, name: "Ada" } } } });
    expect(world.of("access")).toHaveLength(1);
  });

  it("refuses, with no Stripe call, when the live answer lacks billing:manage on that tenant", async () => {
    for (const server of [answers(["tenants:write"]), answers(["billing:manage"], OTHER), answers([])]) {
      const world = setup(server);
      expect(await world.billing()).toMatchObject({ _tag: "Failure", failure: { _tag: "Forbidden", code: "not_allowed" } });
      expect(world.fake.requests).toEqual([]);
    }
  });

  it("refuses with 503, with no Stripe call, when the server is not connected or does not answer", async () => {
    for (const server of [offline, slow]) {
      const world = setup(server);
      expect(await world.billing()).toMatchObject({ _tag: "Failure", failure: { _tag: "ServiceUnavailable", message: "Mattrax Cloud Services couldn't reach your server, try again." } });
      expect(world.fake.requests).toEqual([]);
    }
  });

  it("never bills a self-hosted tenant and never asks its server; an unknown hosted key is not found", async () => {
    const world = setup(answers(["billing:manage"]));
    expect(await world.billing(SELF_HOSTED)).toMatchObject({ _tag: "Failure", failure: { code: "not_billed" } });
    expect(await world.billing(UNKNOWN)).toMatchObject({ _tag: "Failure", failure: { _tag: "NotFound" } });
    expect(world.asked).toEqual([]);
  });

  it("limits only hosted tenants without a live subscription", () => {
    expect([limitFor(limitsFor(true, 1, []), TENANT), limitFor(limitsFor(true, 1, [TENANT]), TENANT), limitFor(limitsFor(false, 1, []), TENANT), limitFor(limitsFor(false, 1, [TENANT]), TENANT)]).toEqual([5, null, null, null]);
  });
});

describe("tenant billing", () => {
  it("checks out a tenant without a subscription on its own customer, then opens that customer's portal once it pays", async () => {
    const world = setup(answers(["billing:manage"]));
    const checkout = value(await world.billing());
    expect(checkout.kind).toBe("checkout");
    const [session] = [...world.fake.checkouts.values()];
    expect(checkout.url).toBe(session?.url);
    const customer = world.fake.customers.get(session?.customer ?? "");
    expect(customer).toMatchObject({ name: "Acme", metadata: { server_key: HOSTED, tenant_id: TENANT } });
    expect(session?.subscriptionMetadata).toEqual({ server_key: HOSTED, tenant_id: TENANT });
    expect(session?.trialDays).toBe(30);
    expect(world.tenant()).toEqual({ stripe_customer_id: customer?.id, stripe_subscription_id: null, subscription_status: null });

    expect(value(await world.billing()).kind).toBe("checkout");
    expect(world.fake.customers.size).toBe(1);

    world.fake.completeCheckout(session?.id ?? "");
    expect(value(await world.billing())).toEqual({ kind: "portal", url: `https://billing.stripe.test/p/${customer?.id}` });
    expect(world.tenant()).toMatchObject({ subscription_status: "trialing" });
    expect(world.limits()).toEqual([null]);
  });

  it("applies subscription events to the tenant and pushes its limit, the same however often or in whatever order they arrive", async () => {
    const world = setup(answers(["billing:manage"]));
    const { session, subscription } = await world.subscribe();
    world.fake.setStatus(subscription?.id ?? "", "past_due");
    world.fake.setStatus(subscription?.id ?? "", "canceled");
    for (const index of [2, 0, 3, 1, 3, 0]) value(await world.deliver(index));
    expect(world.tenant()).toEqual({ stripe_customer_id: session?.customer, stripe_subscription_id: subscription?.id, subscription_status: "canceled" });
    expect(world.limits()).toEqual([5, 5, 5, 5, 5, 5]);
    expect(world.versions()).toEqual(world.versions().toSorted((a, b) => a - b));
    expect(world.versions().at(-1)).toBe(world.storedVersion());
  });

  it("bumps the limit version on every subscription change and only then", async () => {
    const world = setup(answers(["billing:manage"]));
    const { subscription } = await world.subscribe();
    const start = world.storedVersion();
    value(await world.deliver(0));
    const afterStart = world.storedVersion();
    value(await world.deliver(0));
    expect([afterStart, world.storedVersion()]).toEqual([start + 1, start + 1]);
    world.fake.setStatus(subscription?.id ?? "", "past_due");
    value(await world.deliver(world.fake.events.length - 1));
    expect(world.storedVersion()).toBe(start + 2);
  });

  it("cancels a tenant's subscription when its server reports it purged, and limits it again", async () => {
    const world = setup(answers(["billing:manage"]));
    const { subscription } = await world.subscribe();
    value(await world.deliver(0));
    expect(world.limits().at(-1)).toBeNull();
    expect(value(await world.purge(TENANT)).reply).toEqual({ ok: {} });
    expect(world.fake.subscriptions.get(subscription?.id ?? "")?.status).toBe("canceled");
    expect(world.tenant()).toMatchObject({ stripe_subscription_id: subscription?.id, subscription_status: "canceled" });
    expect(world.limits().at(-1)).toBe(5);
    expect(value(await world.purge(OTHER)).reply).toEqual({ ok: {} });
  });

  it("refuses events without a valid signature", async () => {
    const world = setup(answers(["billing:manage"]));
    await world.subscribe();
    const event = world.fake.events[0];
    expect(await world.run(handleStripeWebhook(event?.payload ?? "", "t=1,v1=00"))).toMatchObject({ _tag: "Failure", failure: { code: "invalid_signature" } });
    expect(world.tenant()?.subscription_status).toBeNull();
  });

  it("keeps one live subscription when two Checkouts are both paid", async () => {
    const world = setup(answers(["billing:manage"]));
    value(await world.billing());
    value(await world.billing());
    const [first, second] = [...world.fake.checkouts.values()];
    const kept = world.fake.completeCheckout(first?.id ?? "");
    const duplicate = world.fake.completeCheckout(second?.id ?? "");
    value(await world.deliver(2));
    expect(world.tenant()).toMatchObject({ stripe_subscription_id: kept?.id, subscription_status: "trialing" });
    expect(world.fake.subscriptions.get(duplicate?.id ?? "")?.status).toBe("canceled");
  });
});

describe("daily usage", () => {
  it("meters subscribed tenants' devices above 5 and leaves a subscribed tenant missing from usage alone", async () => {
    const world = setup(answers(["billing:manage"]));
    const { session } = await world.subscribe();
    value(await world.deliver(0));
    world.db.prepare("INSERT INTO tenant_billing (server_key, tenant_id, stripe_customer_id, stripe_subscription_id, subscription_status, updated_at) VALUES (?1, ?2, 'cus_missing', 'sub_missing', 'active', 0)").run(HOSTED, OTHER);
    value(await world.run(reportUsage));
    expect(world.fake.meterEvents.map((event) => ({ customer: event.customer, value: event.value }))).toEqual([{ customer: session?.customer, value: 7 }]);
    expect(world.db.prepare("SELECT subscription_status FROM tenant_billing WHERE tenant_id = ?1").get(OTHER)).toEqual({ subscription_status: "active" });
    expect(world.of("usage")).toHaveLength(1);
    expect(world.asked.every((entry) => entry.keyId === HOSTED)).toBe(true);
  });
});
