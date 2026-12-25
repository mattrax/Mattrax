import { Effect } from "effect";
import type { Layer } from "effect";
import Stripe from "stripe";
import { describe, expect, it } from "vite-plus/test";
import { FakeStripe } from "../../test/fake-stripe";
import type { BillingAction } from "./billing";
import { authorizeBilling, handleStripeWebhook, limitFor, limitsFor, startBilling } from "./billing";
import { handleServerRequest } from "./server-messages";
import type { RequestOutcome } from "./connections";
import { Connections } from "./connections";
import type { CloudRequest } from "./protocol";
import { migratedDatabase, testConfig, testServices } from "./test-d1";

const HOSTED = `sha256:${"d".repeat(64)}`;
const SELF_HOSTED = `sha256:${"e".repeat(64)}`;
const TENANT = "tnt_01ARZ3NDEKTSV4RRFFQ69G5FAV";
const ACCOUNT = { id: "usr_ada", email: "ada@acme.com", emailVerified: true };
const NOW = 1_800_000_000;

type Server = (request: CloudRequest) => RequestOutcome;

const answers = (allowed: boolean): Server => (request) => (request.type === "authorize" ? { ok: { allowed } } : { ok: {} });
const offline: Server = () => ({ error: { code: "not_connected", message: "The server is not connected." } });
const slow: Server = () => ({ error: { code: "timeout", message: "The server did not answer in time." } });
const broken: Server = () => ({ error: { code: "internal", message: "boom" } });

const setup = (options: { readonly server: Server; readonly published: readonly string[] }) => {
  const db = migratedDatabase();
  const fake = new FakeStripe(() => NOW);
  const stripe = new Stripe("sk_test_billing", { httpClient: Stripe.createFetchHttpClient(fake.fetch) });
  const asked: CloudRequest[] = [];
  let server = options.server;
  for (const key of [HOSTED, SELF_HOSTED]) {
    db.prepare("INSERT INTO servers (key_id, public_key, origin, last_seen_at, origin_confirmed) VALUES (?1, 'public', ?2, 0, 1)").run(key, key === HOSTED ? "https://manage.mattrax.app" : "https://mdm.acme.com");
    db.prepare("INSERT INTO tenants (server_key, tenant_id, name, deleted, updated_at) VALUES (?1, ?2, 'Acme', 0, 0)").run(key, TENANT);
    db.prepare("INSERT INTO tenant_access (server_key, tenant_id, kind, value, permissions) VALUES (?1, ?2, 'email_domain', 'acme.com', ?3)").run(key, TENANT, JSON.stringify(options.published));
  }
  const connections = Connections.layer(() => ({
    request: async (request) => {
      asked.push(request);
      return server(request);
    },
  }));
  const layer = testServices(db, { hostedServerKeys: [HOSTED], connections, stripe }) as Layer.Layer<never>;
  const run = <A, E>(effect: Effect.Effect<A, E, unknown>) => Effect.runPromise(Effect.result(effect.pipe(Effect.provide(layer)) as Effect.Effect<A, E, never>));
  const idToken = (audience: string) => Effect.succeed(`token for ${audience}`);
  const decide = (keyId: string, action: BillingAction) => run(authorizeBilling({ account: ACCOUNT, keyId, tenantId: TENANT, action, idToken }));
  const billing = (keyId = HOSTED) => run(startBilling(ACCOUNT, keyId, TENANT, idToken));
  const deliver = async (index: number) => {
    const event = fake.events[index];
    if (!event) throw new Error(`no event ${index}`);
    const signature = await stripe.webhooks.generateTestHeaderStringAsync({ payload: event.payload, secret: testConfig.stripeWebhookSecret });
    return run(handleStripeWebhook(event.payload, signature));
  };
  const tenant = () =>
    db.prepare("SELECT stripe_customer_id, stripe_subscription_id, subscription_status FROM tenants WHERE server_key = ?1 AND tenant_id = ?2").get(HOSTED, TENANT) as {
      stripe_customer_id: string | null;
      stripe_subscription_id: string | null;
      subscription_status: string | null;
    };
  const limits = () => asked.flatMap((request) => (request.type === "limits" ? [limitFor(request.body, TENANT)] : []));
  const versions = () => asked.flatMap((request) => (request.type === "limits" ? [request.body.version] : []));
  const storedVersion = () => (db.prepare("SELECT limits_version FROM servers WHERE key_id = ?1").get(HOSTED) as { limits_version: number }).limits_version;
  const publish = async (tenants: readonly unknown[]) => {
    const result = value(await run(handleServerRequest(HOSTED, "tenants", { tenants }, { reserveApns: Effect.succeed(true), ip: null })));
    if (result.after) value(await run(result.after));
    return result;
  };
  return { db, fake, asked, decide, billing, deliver, tenant, limits, versions, storedVersion, publish, answer: (next: Server) => (server = next) };
};

const value = <A, E>(result: { _tag: "Success"; success: A } | { _tag: "Failure"; failure: E }) => {
  if (result._tag !== "Success") throw new Error(`expected success, got ${JSON.stringify(result.failure)}`);
  return result.success;
};

describe("billing authorisation", () => {
  it("uses the connected server's answer, whatever the published access says", async () => {
    const allowed = setup({ server: answers(true), published: [] });
    expect(value(await allowed.decide(HOSTED, "portal"))).toBe("allowed");
    expect(allowed.asked).toEqual([
      { type: "authorize", body: { id_token: "token for https://manage.mattrax.app", tenant_id: TENANT, permission: "billing:manage", action: "billing.portal" } },
    ]);
    const denied = setup({ server: answers(false), published: ["billing:manage"] });
    expect(value(await denied.decide(HOSTED, "checkout"))).toBe("refused");
    expect(denied.asked[0]).toMatchObject({ body: { action: "billing.checkout" } });
  });

  it("falls back to the published billing:manage only while the server is not connected", async () => {
    expect(value(await setup({ server: offline, published: ["billing:manage"] }).decide(HOSTED, "checkout"))).toBe("allowed");
    expect(value(await setup({ server: offline, published: ["tenants:write"] }).decide(HOSTED, "checkout"))).toBe("refused");
  });

  it("refuses without falling back when the connected server times out or fails", async () => {
    expect(value(await setup({ server: slow, published: ["billing:manage"] }).decide(HOSTED, "portal"))).toBe("unreachable");
    expect(value(await setup({ server: broken, published: ["billing:manage"] }).decide(HOSTED, "checkout"))).toBe("unreachable");
  });

  it("never bills a self-hosted tenant and never asks its server", async () => {
    const world = setup({ server: answers(true), published: ["billing:manage"] });
    expect(value(await world.decide(SELF_HOSTED, "checkout"))).toBe("refused");
    const refused = await world.billing(SELF_HOSTED);
    expect(refused).toMatchObject({ _tag: "Failure", failure: { code: "not_billed" } });
    expect(world.asked).toEqual([]);
  });

  it("limits only hosted tenants without a live subscription", () => {
    expect([limitFor(limitsFor(true, 1, []), TENANT), limitFor(limitsFor(true, 1, [TENANT]), TENANT), limitFor(limitsFor(false, 1, []), TENANT), limitFor(limitsFor(false, 1, [TENANT]), TENANT)]).toEqual([5, null, null, null]);
  });
});

describe("tenant billing", () => {
  it("checks out a tenant without a subscription on its own customer, then opens that customer's portal once it pays", async () => {
    const world = setup({ server: answers(true), published: [] });
    const checkout = value(await world.billing());
    expect(checkout.kind).toBe("checkout");
    const [session] = [...world.fake.checkouts.values()];
    expect(checkout.url).toBe(session?.url);
    const customer = world.fake.customers.get(session?.customer ?? "");
    expect(customer?.metadata).toEqual({ server_key: HOSTED, tenant_id: TENANT });
    expect(session?.subscriptionMetadata).toEqual({ server_key: HOSTED, tenant_id: TENANT });
    expect(session?.trialDays).toBe(30);
    expect(world.tenant()).toEqual({ stripe_customer_id: customer?.id, stripe_subscription_id: null, subscription_status: null });

    expect(value(await world.billing()).kind).toBe("checkout");
    expect(world.fake.customers.size).toBe(1);

    world.fake.completeCheckout(session?.id ?? "");
    const portal = value(await world.billing());
    expect(portal).toEqual({ kind: "portal", url: `https://billing.stripe.test/p/${customer?.id}` });
    expect(world.tenant()).toMatchObject({ subscription_status: "trialing" });
    expect(world.limits()).toEqual([null]);
    expect(world.asked.filter((request) => request.type === "authorize").map((request) => (request.body as { action: string }).action)).toEqual([
      "billing.checkout",
      "billing.checkout",
      "billing.checkout",
      "billing.portal",
    ]);
  });

  it("creates nothing in Stripe when the server refuses or cannot be reached", async () => {
    const world = setup({ server: answers(false), published: ["billing:manage"] });
    expect(await world.billing()).toMatchObject({ _tag: "Failure", failure: { code: "not_allowed" } });
    world.answer(slow);
    expect(await world.billing()).toMatchObject({ _tag: "Failure", failure: { _tag: "ServiceUnavailable", message: "Mattrax Cloud Services couldn't reach your server, try again." } });
    expect([world.fake.customers.size, world.fake.checkouts.size, world.fake.portals.length]).toEqual([0, 0, 0]);
  });

  it("applies subscription events to the tenant and pushes its limit, the same however often or in whatever order they arrive", async () => {
    const world = setup({ server: answers(true), published: [] });
    value(await world.billing());
    const [session] = [...world.fake.checkouts.values()];
    const subscription = world.fake.completeCheckout(session?.id ?? "");
    world.fake.setStatus(subscription?.id ?? "", "past_due");
    world.fake.setStatus(subscription?.id ?? "", "canceled");
    for (const index of [2, 0, 3, 1, 3, 0]) value(await world.deliver(index));
    expect(world.tenant()).toEqual({ stripe_customer_id: session?.customer, stripe_subscription_id: subscription?.id, subscription_status: "canceled" });
    expect(world.limits()).toEqual([5, 5, 5, 5, 5, 5]);
    expect(world.versions()).toEqual(world.versions().toSorted((a, b) => a - b));
    expect(world.versions().at(-1)).toBe(world.storedVersion());
    expect(world.storedVersion()).toBeGreaterThan(0);
  });

  it("bumps the limit version on every subscription change and only then", async () => {
    const world = setup({ server: answers(true), published: [] });
    value(await world.billing());
    const [session] = [...world.fake.checkouts.values()];
    const subscription = world.fake.completeCheckout(session?.id ?? "");
    const start = world.storedVersion();
    value(await world.deliver(0));
    const afterStart = world.storedVersion();
    value(await world.deliver(0));
    expect([afterStart, world.storedVersion()]).toEqual([start + 1, start + 1]);
    world.fake.setStatus(subscription?.id ?? "", "past_due");
    value(await world.deliver(world.fake.events.length - 1));
    expect(world.storedVersion()).toBe(start + 2);
  });

  it("asks the server before making any Stripe call", async () => {
    const world = setup({ server: answers(true), published: [] });
    value(await world.billing());
    const [session] = [...world.fake.checkouts.values()];
    world.fake.completeCheckout(session?.id ?? "");
    world.answer(answers(false));
    world.fake.requests.length = 0;
    expect(await world.billing()).toMatchObject({ _tag: "Failure", failure: { code: "not_allowed" } });
    world.answer(slow);
    expect(await world.billing()).toMatchObject({ _tag: "Failure", failure: { _tag: "ServiceUnavailable" } });
    expect(world.fake.requests).toEqual([]);
    expect(world.tenant().subscription_status).toBeNull();
  });

  it("cancels the subscription of a tenant its server purged, and keeps the billing columns of tenants it still publishes", async () => {
    const world = setup({ server: answers(true), published: [] });
    value(await world.billing());
    const [session] = [...world.fake.checkouts.values()];
    const subscription = world.fake.completeCheckout(session?.id ?? "");
    value(await world.deliver(0));
    const live = world.tenant();
    await world.publish([{ id: TENANT, name: "Acme", deleted: true, access: [] }]);
    expect(world.tenant()).toEqual(live);
    expect(world.fake.subscriptions.get(subscription?.id ?? "")?.status).toBe("trialing");
    await world.publish([]);
    expect(world.fake.subscriptions.get(subscription?.id ?? "")?.status).toBe("canceled");
    expect(world.tenant()).toMatchObject({ stripe_subscription_id: subscription?.id, subscription_status: "canceled" });
  });

  it("refuses events without a valid signature", async () => {
    const world = setup({ server: answers(true), published: [] });
    value(await world.billing());
    const [session] = [...world.fake.checkouts.values()];
    world.fake.completeCheckout(session?.id ?? "");
    const event = world.fake.events[0];
    expect(await Effect.runPromise(Effect.result(handleStripeWebhook(event?.payload ?? "", "t=1,v1=00").pipe(Effect.provide(testServices(world.db) as Layer.Layer<never>)) as Effect.Effect<unknown, unknown, never>))).toMatchObject({
      _tag: "Failure",
      failure: { code: "invalid_signature" },
    });
    expect(world.tenant().subscription_status).toBeNull();
  });

  it("keeps one live subscription when two Checkouts are both paid", async () => {
    const world = setup({ server: answers(true), published: [] });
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