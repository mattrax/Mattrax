import { PRICE_LOOKUP_KEYS } from "../src/services/stripe";

export type FormValue = string | FormValue[] | { [key: string]: FormValue };
type Json = { [key: string]: FormValue };

export interface FakePrice {
  readonly id: string;
  readonly object: "price";
  readonly active: boolean;
  readonly currency: "usd";
  readonly billing_scheme: "per_unit";
  readonly lookup_key: string;
  readonly product: string;
  readonly unit_amount: number;
  readonly recurring: { readonly interval: "month"; readonly interval_count: 1; readonly usage_type: "licensed" | "metered" };
}

export interface FakeItem {
  id: string;
  object: "subscription_item";
  subscription: string;
  price: FakePrice;
  quantity?: number;
  current_period_start: number;
  current_period_end: number;
}

export interface FakeSubscription {
  id: string;
  object: "subscription";
  customer: string;
  status: string;
  metadata: Record<string, string>;
  items: { object: "list"; data: FakeItem[] };
  trial_start: number | null;
  trial_end: number | null;
  cancel_at_period_end: boolean;
  cancel_at: number | null;
  canceled_at: number | null;
  ended_at: number | null;
  schedule: null;
  created: number;
}

export interface FakeCheckout {
  id: string;
  object: "checkout.session";
  mode: "subscription";
  status: "open" | "complete" | "expired";
  payment_status: "unpaid" | "paid" | "no_payment_required";
  customer: string | null;
  client_reference_id: string | null;
  metadata: Record<string, string>;
  success_url: string;
  cancel_url: string;
  url: string;
  subscription: string | null;
  lineItems: { price: string; quantity?: number }[];
  trialDays: number | null;
  subscriptionMetadata: Record<string, string>;
}

export interface FakeEvent {
  readonly id: string;
  readonly type: string;
  readonly subscription: string;
  readonly sequence: number;
  readonly payload: string;
}

export interface MeterEvent {
  readonly identifier: string;
  readonly customer: string;
  readonly value: number;
  readonly at: number;
}

const LIVE = new Set(["active", "trialing", "past_due"]);

export const isLiveStatus = (status: string) => LIVE.has(status);

function parseForm(text: string): Json {
  const root: Json = {};
  for (const [key, value] of new URLSearchParams(text)) {
    const path = key.replaceAll("]", "").split("[");
    let node: Json = root;
    path.forEach((part, index) => {
      if (index === path.length - 1) {
        node[part] = value;
        return;
      }
      const child = node[part];
      const next: Json = typeof child === "object" && !Array.isArray(child) ? child : {};
      node[part] = next;
      node = next;
    });
  }
  return objectOf(arrays(root));
}

function arrays(value: FormValue): FormValue {
  if (typeof value === "string") return value;
  if (Array.isArray(value)) return value.map(arrays);
  const entries = Object.entries(value).map(([key, child]) => [key, arrays(child)] as const);
  if (entries.length > 0 && entries.every(([key]) => /^\d+$/.test(key))) {
    return entries.toSorted(([a], [b]) => Number(a) - Number(b)).map(([, child]) => child);
  }
  return Object.fromEntries(entries);
}

const objectOf = (value: FormValue | undefined): Json => (typeof value === "object" && !Array.isArray(value) ? value : {});
const listOf = (value: FormValue | undefined): FormValue[] => (Array.isArray(value) ? value : []);
const textOf = (value: FormValue | undefined): string | undefined => (typeof value === "string" ? value : undefined);
const stringsOf = (value: FormValue | undefined): Record<string, string> =>
  Object.fromEntries(Object.entries(objectOf(value)).flatMap(([key, child]) => (typeof child === "string" ? [[key, child]] : [])));

const clone = <T>(value: T): T => structuredClone(value);

/**
 * Stripe at the network boundary: the Worker's real Stripe SDK sends its HTTP
 * requests here. It keeps the customers, subscriptions, Checkout sessions and
 * meter events the app creates, and queues the webhook events Stripe would
 * send, each a snapshot of the object when the change happened.
 */
export class FakeStripe {
  readonly prices: FakePrice[] = [
    {
      id: "price_self_hosted_v1",
      object: "price",
      active: true,
      currency: "usd",
      billing_scheme: "per_unit",
      lookup_key: PRICE_LOOKUP_KEYS.selfHosted,
      product: "prod_self_hosted",
      unit_amount: 1000,
      recurring: { interval: "month", interval_count: 1, usage_type: "licensed" },
    },
    {
      id: "price_cloud_device_v1",
      object: "price",
      active: true,
      currency: "usd",
      billing_scheme: "per_unit",
      lookup_key: PRICE_LOOKUP_KEYS.cloudDevice,
      product: "prod_cloud_device",
      unit_amount: 300,
      recurring: { interval: "month", interval_count: 1, usage_type: "metered" },
    },
  ];
  readonly customers = new Map<string, { id: string; object: "customer"; name: string; metadata: Record<string, string> }>();
  readonly subscriptions = new Map<string, FakeSubscription>();
  readonly checkouts = new Map<string, FakeCheckout>();
  readonly meterEvents: MeterEvent[] = [];
  readonly events: FakeEvent[] = [];
  readonly unknownRequests: string[] = [];
  outage = false;
  private counter = 0;
  private sequence = 0;

  constructor(private readonly now: () => number) {}

  private nextId(prefix: string) {
    this.counter += 1;
    return `${prefix}_${String(this.counter).padStart(6, "0")}`;
  }

  private emit(type: string, subscription: string, object: unknown) {
    this.sequence += 1;
    const id = this.nextId("evt");
    const payload = JSON.stringify({
      id,
      object: "event",
      type,
      api_version: "2026-12-16.endive",
      created: this.now(),
      livemode: false,
      pending_webhooks: 1,
      request: null,
      data: { object: clone(object) },
    });
    this.events.push({ id, type, subscription, sequence: this.sequence, payload });
  }

  /**
   * What `scripts/stripe-sync.mjs price` does when the self-hosted price
   * changes: a new price takes the lookup key and the old one is archived.
   * Subscriptions keep the items they have on the old price.
   */
  repriceSelfHosted() {
    const index = this.prices.findIndex((price) => price.active && price.lookup_key === PRICE_LOOKUP_KEYS.selfHosted);
    const old = this.prices[index];
    if (!old) return;
    const version = this.prices.filter((price) => price.product === old.product).length + 1;
    const archived = { ...old, active: false, lookup_key: "" };
    this.prices.splice(index, 1, archived);
    for (const subscription of this.subscriptions.values()) {
      for (const item of subscription.items.data) if (item.price.id === old.id) item.price = archived;
    }
    this.prices.push({ ...old, id: `price_self_hosted_v${version}`, unit_amount: old.unit_amount + 100 });
  }

  priceById(id: string) {
    return this.prices.find((price) => price.id === id);
  }

  liveSubscriptionsOf(customer: string) {
    return [...this.subscriptions.values()].filter((subscription) => subscription.customer === customer && isLiveStatus(subscription.status));
  }

  /** Completes Checkout as the customer paying: the subscription starts, trialing when the session offered a trial. */
  completeCheckout(id: string) {
    const session = this.checkouts.get(id);
    if (!session || session.status !== "open" || !session.customer) return null;
    const now = this.now();
    const subscriptionId = this.nextId("sub");
    const trialEnd = session.trialDays ? now + session.trialDays * 86_400 : null;
    const subscription: FakeSubscription = {
      id: subscriptionId,
      object: "subscription",
      customer: session.customer,
      status: trialEnd ? "trialing" : "active",
      metadata: { ...session.subscriptionMetadata },
      items: {
        object: "list",
        data: session.lineItems.map((line) => {
          const price = this.priceById(line.price);
          if (!price) throw new Error(`Checkout used an unknown price ${line.price}`);
          return {
            id: this.nextId("si"),
            object: "subscription_item" as const,
            subscription: subscriptionId,
            price,
            ...(price.recurring.usage_type === "licensed" ? { quantity: line.quantity ?? 1 } : null),
            current_period_start: now,
            current_period_end: now + 30 * 86_400,
          };
        }),
      },
      trial_start: trialEnd ? now : null,
      trial_end: trialEnd,
      cancel_at_period_end: false,
      cancel_at: null,
      canceled_at: null,
      ended_at: null,
      schedule: null,
      created: now,
    };
    this.subscriptions.set(subscriptionId, subscription);
    session.status = "complete";
    session.subscription = subscriptionId;
    session.payment_status = trialEnd ? "no_payment_required" : "paid";
    this.emit("customer.subscription.created", subscriptionId, subscription);
    this.emit("checkout.session.completed", subscriptionId, this.checkoutObject(session));
    return subscription;
  }

  abandonCheckout(id: string) {
    const session = this.checkouts.get(id);
    if (session?.status === "open") session.status = "expired";
  }

  setStatus(id: string, status: string) {
    const subscription = this.subscriptions.get(id);
    if (!subscription || subscription.status === "canceled") return;
    subscription.status = status;
    if (status === "canceled") {
      subscription.canceled_at = this.now();
      subscription.ended_at = this.now();
      this.emit("customer.subscription.deleted", id, subscription);
    } else {
      this.emit("customer.subscription.updated", id, subscription);
    }
  }

  /** Trials end on their own, as they do in Stripe. */
  tick() {
    for (const subscription of this.subscriptions.values()) {
      if (subscription.status === "trialing" && subscription.trial_end !== null && subscription.trial_end <= this.now()) {
        subscription.status = "active";
        this.emit("customer.subscription.updated", subscription.id, subscription);
      }
    }
  }

  selfHostedQuantity(subscription: FakeSubscription) {
    return subscription.items.data
      .filter((item) => item.price.product === "prod_self_hosted")
      .reduce((total, item) => total + (item.quantity ?? 0), 0);
  }

  private checkoutObject(session: FakeCheckout) {
    const { lineItems: _lineItems, trialDays: _trialDays, subscriptionMetadata: _metadata, ...object } = session;
    return object;
  }

  private list(data: unknown[], url: string) {
    return { object: "list", data, has_more: false, url };
  }

  private error(status: number, message: string) {
    return Response.json({ error: { type: "invalid_request_error", message } }, { status });
  }

  readonly fetch = async (input: RequestInfo | URL, init?: RequestInit): Promise<Response> => {
    const url = new URL(typeof input === "string" ? input : input instanceof URL ? input.href : input.url);
    const method = (init?.method ?? "GET").toUpperCase();
    if (this.outage) {
      return Response.json(
        { error: { type: "api_error", message: "Stripe is unavailable." } },
        { status: 500, headers: { "stripe-should-retry": "false" } },
      );
    }
    const params = method === "GET" || method === "DELETE" ? parseForm(url.search.slice(1)) : parseForm(typeof init?.body === "string" ? init.body : "");
    const path = url.pathname;
    const route = `${method} ${path}`;
    let match: RegExpMatchArray | null;

    if (route === "GET /v1/prices") {
      const keys = listOf(params.lookup_keys).filter((key): key is string => typeof key === "string");
      return Response.json(this.list(this.prices.filter((price) => price.active && (keys.length === 0 || keys.includes(price.lookup_key))), path));
    }
    if ((match = route.match(/^GET \/v1\/prices\/([^/]+)$/))) {
      const price = this.priceById(match[1] ?? "");
      return price ? Response.json(price) : this.error(404, "No such price");
    }
    if (route === "GET /v1/customers/search") {
      const organization = /metadata\["organizationId"\]:"([^"]+)"/.exec(textOf(params.query) ?? "")?.[1];
      const found = [...this.customers.values()].filter((customer) => organization && customer.metadata.organizationId === organization);
      return Response.json({ object: "search_result", data: found.slice(0, 1), has_more: false, url: path });
    }
    if (route === "GET /v1/customers") return Response.json(this.list([...this.customers.values()], path));
    if (route === "POST /v1/customers") {
      const customer = { id: this.nextId("cus"), object: "customer" as const, name: textOf(params.name) ?? "", metadata: stringsOf(params.metadata) };
      this.customers.set(customer.id, customer);
      return Response.json(customer);
    }
    if ((match = route.match(/^(GET|POST) \/v1\/customers\/([^/]+)$/))) {
      const customer = this.customers.get(match[2] ?? "");
      return customer ? Response.json(customer) : this.error(404, "No such customer");
    }
    if (route === "GET /v1/subscriptions") {
      const status = textOf(params.status);
      const found = [...this.subscriptions.values()].filter(
        (subscription) =>
          subscription.customer === params.customer &&
          (status === "all" || (status ? subscription.status === status : subscription.status !== "canceled")),
      );
      return Response.json(this.list(found, path));
    }
    if ((match = route.match(/^GET \/v1\/subscriptions\/([^/]+)$/))) {
      const subscription = this.subscriptions.get(match[1] ?? "");
      return subscription ? Response.json(subscription) : this.error(404, "No such subscription");
    }
    if ((match = route.match(/^DELETE \/v1\/subscriptions\/([^/]+)$/))) {
      const subscription = this.subscriptions.get(match[1] ?? "");
      if (!subscription) return this.error(404, "No such subscription");
      this.setStatus(subscription.id, "canceled");
      return Response.json(subscription);
    }
    if (route === "POST /v1/checkout/sessions") {
      const id = this.nextId("cs");
      const subscriptionData = objectOf(params.subscription_data);
      const trialDays = textOf(subscriptionData.trial_period_days);
      const session: FakeCheckout = {
        id,
        object: "checkout.session",
        mode: "subscription",
        status: "open",
        payment_status: "unpaid",
        customer: textOf(params.customer) ?? null,
        client_reference_id: textOf(params.client_reference_id) ?? null,
        metadata: stringsOf(params.metadata),
        success_url: (textOf(params.success_url) ?? "").replaceAll("{CHECKOUT_SESSION_ID}", id),
        cancel_url: textOf(params.cancel_url) ?? "",
        url: `https://checkout.stripe.test/c/${id}`,
        subscription: null,
        lineItems: listOf(params.line_items).map((entry) => {
          const line = objectOf(entry);
          const quantity = textOf(line.quantity);
          return { price: textOf(line.price) ?? "", ...(quantity === undefined ? null : { quantity: Number(quantity) }) };
        }),
        trialDays: trialDays === undefined ? null : Number(trialDays),
        subscriptionMetadata: stringsOf(subscriptionData.metadata),
      };
      if (session.lineItems.some((line) => !this.priceById(line.price)?.active)) return this.error(400, "A line item's price is missing or archived");
      this.checkouts.set(id, session);
      return Response.json(this.checkoutObject(session));
    }
    if ((match = route.match(/^GET \/v1\/checkout\/sessions\/([^/]+)$/))) {
      const session = this.checkouts.get(match[1] ?? "");
      return session ? Response.json(this.checkoutObject(session)) : this.error(404, "No such checkout session");
    }
    if (route === "POST /v1/subscription_items") {
      const subscription = this.subscriptions.get(textOf(params.subscription) ?? "");
      const price = this.priceById(textOf(params.price) ?? "");
      if (!subscription || !price) return this.error(404, "No such subscription or price");
      if (!price.active) return this.error(400, "The price is archived");
      if (subscription.items.data.some((item) => item.price.id === price.id)) return this.error(400, "The price is already on the subscription");
      const item: FakeItem = {
        id: this.nextId("si"),
        object: "subscription_item",
        subscription: subscription.id,
        price,
        quantity: Number(textOf(params.quantity) ?? 1),
        current_period_start: subscription.created,
        current_period_end: subscription.created + 30 * 86_400,
      };
      subscription.items.data.push(item);
      this.emit("customer.subscription.updated", subscription.id, subscription);
      return Response.json(item);
    }
    if ((match = route.match(/^(POST|DELETE) \/v1\/subscription_items\/([^/]+)$/))) {
      const id = match[2] ?? "";
      const subscription = [...this.subscriptions.values()].find((candidate) => candidate.items.data.some((item) => item.id === id));
      const item = subscription?.items.data.find((candidate) => candidate.id === id);
      if (!subscription || !item) return this.error(404, "No such subscription item");
      if (match[1] === "DELETE") subscription.items.data = subscription.items.data.filter((candidate) => candidate.id !== id);
      else item.quantity = Number(textOf(params.quantity) ?? item.quantity);
      this.emit("customer.subscription.updated", subscription.id, subscription);
      return Response.json(match[1] === "DELETE" ? { id, object: "subscription_item", deleted: true } : item);
    }
    if (route === "POST /v1/billing/meter_events") {
      const payload = objectOf(params.payload);
      const event = {
        identifier: textOf(params.identifier) ?? "",
        customer: textOf(payload.stripe_customer_id) ?? "",
        value: Number(textOf(payload.value)),
        at: this.now(),
      };
      this.meterEvents.push(event);
      return Response.json({ object: "billing.meter_event", event_name: textOf(params.event_name), ...event });
    }
    this.unknownRequests.push(route);
    return this.error(404, `The fake Stripe does not handle ${route}`);
  };
}
