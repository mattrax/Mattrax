import { Clock, Effect } from "effect";
import type { Layer } from "effect";
import Stripe from "stripe";
import { describe, expect, it } from "vite-plus/test";
import { billingAccess, customerQuery, decideUsage, planBilling, startBilling } from "../billing/billing";
import type { RequestOutcome } from "../tenancy/connections";
import { Connections } from "../tenancy/connections";
import type { CloudRequest } from "../tenancy/protocol";
import { handleServerRequest } from "./server-messages";
import type { MessageResult } from "./server-messages";
import { migratedDatabase, testServices } from "../testing/test-d1";

const HOSTED = `sha256:${"d".repeat(64)}`;
const SELF_HOSTED = `sha256:${"e".repeat(64)}`;
const TENANT = "tnt_01ARZ3NDEKTSV4RRFFQ69G5FAV";
const OTHER = "tnt_01ARZ3NDEKTSV4RRFFQ69G5FAW";
const NOW = 1_767_225_600;
const ACCOUNT = { id: "usr_ada", name: "Ada", email: "ada@acme.com", emailVerified: true };

type Server = (request: CloudRequest) => RequestOutcome;

const answers =
  (permissions: readonly string[], tenant = TENANT): Server =>
  () => ({ ok: { tenants: [{ tenant_id: tenant, name: "Acme", permissions: [...permissions] }] } });
const offline: Server = () => ({ error: { code: "not_connected", message: "The server is not connected." } });
const slow: Server = () => ({ error: { code: "timeout", message: "The server did not answer in time." } });

class StripeStub {
  readonly customers: { id: string; metadata: Record<string, string> }[] = [];
  readonly subscriptions: { id: string; object: "subscription"; customer: string; status: string; items: { object: "list"; data: { current_period_end: number }[] } }[] = [];
  readonly requests: string[] = [];
  readonly sent = new Map<string, URLSearchParams[]>();
  readonly idempotencyKeys: (string | null)[] = [];
  down = false;

  customer(keyId = HOSTED, tenant = TENANT) {
    const customer = { id: `cus_${this.customers.length + 1}`, metadata: { server_key: keyId, tenant_id: tenant } };
    this.customers.push(customer);
    return customer.id;
  }

  subscription(customer: string, status: string, periodEnds: readonly number[] = [NOW + 86_400]) {
    const data = periodEnds.map((current_period_end) => ({ current_period_end }));
    this.subscriptions.push({ id: `sub_${this.subscriptions.length + 1}`, object: "subscription", customer, status, items: { object: "list", data } });
  }

  params(route: string) {
    return this.sent.get(route) ?? [];
  }

  readonly fetch = async (input: RequestInfo | URL, init?: RequestInit): Promise<Response> => {
    if (this.down) return Response.json({ error: { type: "api_error", message: "down" } }, { status: 500, headers: { "stripe-should-retry": "false" } });
    const url = new URL(String(input instanceof Request ? input.url : input));
    const method = init?.method ?? "GET";
    const params = new URLSearchParams(method === "POST" ? String(init?.body ?? "") : url.search);
    const route = `${method} ${url.pathname}`;
    this.requests.push(route);
    this.sent.set(route, [...this.params(route), params]);
    const list = (data: unknown[]) => Response.json({ object: "list", data, has_more: false, url: url.pathname });
    if (route === "GET /v1/customers/search") {
      return Response.json({ object: "search_result", data: this.customers.filter((customer) => customerQuery(customer.metadata.server_key ?? "", customer.metadata.tenant_id ?? "") === params.get("query")), has_more: false, url: url.pathname });
    }
    if (route === "POST /v1/customers") {
      this.idempotencyKeys.push(new Headers(init?.headers).get("idempotency-key"));
      const id = this.customer(params.get("metadata[server_key]") ?? "", params.get("metadata[tenant_id]") ?? "");
      return Response.json({ id, object: "customer" });
    }
    if (route === "GET /v1/subscriptions") return list(this.subscriptions.filter((subscription) => subscription.customer === params.get("customer")));
    const cancel = route.match(/^DELETE \/v1\/subscriptions\/(.+)$/);
    const cancelled = this.subscriptions.find((subscription) => subscription.id === cancel?.[1]);
    if (cancelled) {
      cancelled.status = "canceled";
      return Response.json(cancelled);
    }
    if (route === "GET /v1/prices") return list([{ id: "price_cloud", object: "price", lookup_key: "mattrax_cloud_device_monthly" }]);
    if (route === "POST /v1/checkout/sessions") return Response.json({ id: "cs_1", object: "checkout.session", url: `https://checkout.stripe.test/${params.get("customer")}` });
    if (route === "POST /v1/billing_portal/sessions") return Response.json({ id: "bps_1", object: "billing_portal.session", url: `https://billing.stripe.test/${params.get("customer")}` });
    if (route === "POST /v1/billing/meter_events") return Response.json({ object: "billing.meter_event" });
    return Response.json({ error: { type: "invalid_request_error", message: `unhandled ${route}` } }, { status: 404 });
  };
}

const setup = (server: Server = answers(["billing:manage"])) => {
  const stub = new StripeStub();
  const stripe = new Stripe("sk_test_billing", { httpClient: Stripe.createFetchHttpClient(stub.fetch), maxNetworkRetries: 0 });
  const asked: { keyId: string; request: CloudRequest }[] = [];
  const connections = Connections.layer((keyId) => ({
    request: async (request) => {
      asked.push({ keyId, request });
      return server(request);
    },
    origin: async () => null,
  }));
  const layer = testServices(migratedDatabase(), { hostedServerKeys: [HOSTED], connections, stripe }) as Layer.Layer<never>;
  const run = <A, E>(effect: Effect.Effect<A, E, unknown>) => Effect.runPromise(Effect.result(effect.pipe(Effect.provide(layer)) as Effect.Effect<A, E, never>));
  const billing = (keyId = HOSTED, tenant = TENANT) => run(startBilling(ACCOUNT, keyId, tenant));
  const clock: Clock.Clock = {
    currentTimeMillisUnsafe: () => NOW * 1000,
    currentTimeMillis: Effect.succeed(NOW * 1000),
    currentTimeNanosUnsafe: () => BigInt(NOW) * 1_000_000_000n,
    currentTimeNanos: Effect.succeed(BigInt(NOW) * 1_000_000_000n),
    monotonicTimeNanosUnsafe: () => BigInt(NOW) * 1_000_000_000n,
    monotonicTimeNanos: Effect.succeed(BigInt(NOW) * 1_000_000_000n),
    sleep: () => Effect.void,
  };
  const send = async (keyId: string, type: string, body: unknown) =>
    (
      await Effect.runPromise(
        handleServerRequest(keyId, type, body, { reserveApns: Effect.succeed(true), clientSecret: Effect.succeed("secret"), ip: null }).pipe(
          Effect.provide(layer),
          Effect.provideService(Clock.Clock, clock),
        ) as Effect.Effect<MessageResult>,
      )
    ).reply;
  return { stub, asked, billing, send };
};

const value = <A, E>(result: { _tag: "Success"; success: A } | { _tag: "Failure"; failure: E }) => {
  if (result._tag !== "Success") throw new Error(`expected success, got ${JSON.stringify(result.failure)}`);
  return result.success;
};

describe("billing permission", () => {
  it("asks the hosted server live for the account's access before anything else", async () => {
    const world = setup();
    value(await world.billing());
    expect(world.asked).toEqual([{ keyId: HOSTED, request: { type: "access", body: { account: { sub: "usr_ada", email: "ada@acme.com", email_verified: true, name: "Ada" } } } }]);
  });

  it("refuses, with no Stripe call, without billing:manage on that tenant or when the server doesn't answer", async () => {
    for (const [server, failure] of [
      [answers(["tenants:write"]), { _tag: "Forbidden", code: "not_allowed" }],
      [answers(["billing:manage"], OTHER), { _tag: "Forbidden", code: "not_allowed" }],
      [offline, { _tag: "ServiceUnavailable", message: "Mattrax Cloud Services couldn't reach your server, try again." }],
      [slow, { _tag: "ServiceUnavailable" }],
    ] as const) {
      const world = setup(server);
      expect(await world.billing()).toMatchObject({ _tag: "Failure", failure });
      expect(world.stub.requests).toEqual([]);
    }
  });

  it("never bills a self-hosted tenant and never asks its server", async () => {
    const world = setup();
    expect(await world.billing(SELF_HOSTED)).toMatchObject({ _tag: "Failure", failure: { code: "not_billed" } });
    expect(world.asked).toEqual([]);
  });
});

describe("tenant billing", () => {
  it("creates the tenant's customer once, idempotently, and checks it out with a trial", async () => {
    const world = setup();
    expect(value(await world.billing())).toEqual({ kind: "checkout", url: "https://checkout.stripe.test/cus_1" });
    expect(value(await world.billing())).toEqual({ kind: "checkout", url: "https://checkout.stripe.test/cus_1" });
    expect(world.stub.customers).toEqual([{ id: "cus_1", metadata: { server_key: HOSTED, tenant_id: TENANT } }]);
    expect(world.stub.idempotencyKeys).toEqual([`customer:${HOSTED}:${TENANT}`]);
    const [checkout] = world.stub.params("POST /v1/checkout/sessions");
    expect(checkout?.get("subscription_data[trial_period_days]")).toBe("30");
    expect([checkout?.get("subscription_data[metadata][server_key]"), checkout?.get("subscription_data[metadata][tenant_id]")]).toEqual([HOSTED, TENANT]);
  });

  it("opens the portal of the customer with a live subscription, and checks out without a trial once one has ended", async () => {
    const world = setup();
    world.stub.customer(HOSTED, OTHER);
    const first = world.stub.customer();
    const second = world.stub.customer();
    world.stub.subscription(first, "canceled");
    expect(value(await world.billing())).toEqual({ kind: "checkout", url: `https://checkout.stripe.test/${first}` });
    expect(world.stub.params("POST /v1/checkout/sessions")[0]?.has("subscription_data[trial_period_days]")).toBe(false);
    world.stub.subscription(second, "past_due");
    expect(value(await world.billing())).toEqual({ kind: "portal", url: `https://billing.stripe.test/${second}` });
    expect(world.stub.params("POST /v1/customers")).toEqual([]);
  });

  it("cancels every live subscription of a purged tenant", async () => {
    const world = setup();
    const customer = world.stub.customer();
    world.stub.subscription(customer, "active");
    world.stub.subscription(customer, "trialing");
    world.stub.subscription(customer, "canceled");
    world.stub.subscription(world.stub.customer(HOSTED, OTHER), "active");
    expect(await world.send(HOSTED, "purged", { tenant_id: TENANT })).toEqual({ ok: {} });
    expect(world.stub.subscriptions.map((subscription) => subscription.status)).toEqual(["canceled", "canceled", "canceled", "active"]);
  });
});

describe("usage", () => {
  it("allows an unsubscribed hosted tenant its free devices for an hour, without metering", async () => {
    const world = setup();
    world.stub.subscription(world.stub.customer(), "canceled");
    for (const active_devices of [4, 5, 12]) {
      expect(await world.send(HOSTED, "usage", { tenant_id: TENANT, active_devices })).toEqual({ ok: { allowed_devices: 5, free_devices: 5, valid_until: NOW + 3600 } });
    }
    expect(world.stub.params("POST /v1/billing/meter_events")).toEqual([]);
  });

  it("meters a subscribed tenant's devices above the free ones and allows it any number until its period ends", async () => {
    const world = setup();
    world.stub.subscription(world.stub.customer(), "trialing", [NOW + 900, NOW + 600]);
    for (const active_devices of [12, 3]) {
      expect(await world.send(HOSTED, "usage", { tenant_id: TENANT, active_devices })).toEqual({ ok: { allowed_devices: null, free_devices: 5, valid_until: NOW + 600 } });
    }
    expect(world.stub.params("POST /v1/billing/meter_events").map((params) => [params.get("event_name"), params.get("payload[stripe_customer_id]"), params.get("payload[value]")])).toEqual([
      ["mattrax_cloud_active_devices", "cus_1", "7"],
      ["mattrax_cloud_active_devices", "cus_1", "0"],
    ]);
  });

  it("answers with an error when Stripe fails, so the server keeps its allowance", async () => {
    const world = setup();
    world.stub.down = true;
    expect(await world.send(HOSTED, "usage", { tenant_id: TENANT, active_devices: 12 })).toMatchObject({ error: { code: "services_unavailable" } });
  });
});

describe("billing decisions", () => {
  const customer = (id: string) => ({ id });
  const subscription = (customerId: string, ends: readonly number[] = [NOW + 900]) => ({
    customer: customerId,
    items: { data: ends.map((current_period_end) => ({ current_period_end })) },
  });

  it("chooses the portal for a live subscription and checkout with a trial only for a first subscription", () => {
    expect(planBilling({ customers: [customer("cus_1")], subscriptions: [{ status: "canceled" }], live: [subscription("cus_1")] })).toEqual({
      kind: "portal",
      customer: "cus_1",
    });
    expect(planBilling({ customers: [], subscriptions: [], live: [] })).toEqual({ kind: "checkout", existingCustomer: null, trial: true });
    expect(planBilling({ customers: [customer("cus_2")], subscriptions: [{ status: "canceled" }], live: [] })).toEqual({
      kind: "checkout",
      existingCustomer: "cus_2",
      trial: false,
    });
  });

  it("derives the allowance and metered usage from the live subscription and free device count", () => {
    expect(
      decideUsage({ hosted: false, activeDevices: 100, freeDevices: 5, now: NOW, live: subscription("cus_1") }),
    ).toBeNull();
    expect(decideUsage({ hosted: true, activeDevices: 12, freeDevices: 5, now: NOW, live: null })).toEqual({
      allowance: { allowed_devices: 5, free_devices: 5, valid_until: NOW + 3600 },
      meter: null,
    });
    expect(decideUsage({ hosted: true, activeDevices: 12, freeDevices: 5, now: NOW, live: subscription("cus_1", [NOW + 900, NOW + 600]) })).toEqual({
      allowance: { allowed_devices: null, free_devices: 5, valid_until: NOW + 600 },
      meter: { customer: "cus_1", value: 7 },
    });
    expect(decideUsage({ hosted: true, activeDevices: 3, freeDevices: 5, now: NOW, live: subscription("cus_1", []) })).toEqual({
      allowance: { allowed_devices: null, free_devices: 5, valid_until: NOW + 3600 },
      meter: { customer: "cus_1", value: 0 },
    });
  });

  it("classifies an access answer as unreachable, forbidden or permitted", () => {
    const tenant = { tenant_id: TENANT, name: "Acme", permissions: ["billing:manage"] };
    expect(billingAccess(null, TENANT)).toEqual({ kind: "unreachable" });
    expect(billingAccess({ tenants: [{ tenant_id: TENANT, name: "Acme", permissions: [] }] }, TENANT)).toEqual({ kind: "forbidden" });
    expect(billingAccess({ tenants: [tenant] }, TENANT)).toEqual({ kind: "ok", tenant });
  });
});
