/** An in-memory Stripe for tests. Only the calls billing makes, with the state they read back. */
import { Effect, Layer } from "effect";
import { Stripe, StripeError } from './stripe';
import type { NewCheckoutSession, NewMeterEvent, StripeCheckoutSession, StripeSubscription } from './stripe';

interface FakeSession extends StripeCheckoutSession, NewCheckoutSession {}

export interface FakeStripe {
  readonly layer: Layer.Layer<Stripe>;
  readonly sessions: Map<string, FakeSession>;
  readonly subscriptions: Map<string, StripeSubscription>;
  readonly customers: Map<string, { readonly email: string | null; readonly idempotencyKey: string; readonly metadata: Readonly<Record<string, string>> }>;
  readonly meterEvents: NewMeterEvent[];
  readonly portalSessions: { readonly customer: string; readonly returnUrl: string }[];
  /** Every call, such as `getSubscription sub_1`. */
  readonly calls: string[];
  /** While true, every call fails like an outage. */
  readonly down: { value: boolean };
  /** Subscriptions per list page, to exercise pagination. */
  readonly pageSize: { value: number };
  /** Complete a Checkout session as Stripe would, creating its subscription. */
  complete(sessionId: string, status?: string): StripeSubscription;
  /** Add a subscription Checkout did not create, such as a duplicate. */
  addSubscription(linkId: string, status: string): StripeSubscription;
  setStatus(subscriptionId: string, status: string): void;
  /** Move a subscription's current billing period. */
  setPeriod(subscriptionId: string, start: number, end: number): void;
}

export function fakeStripe(now: () => number): FakeStripe {
  const sessions = new Map<string, FakeSession>();
  const subscriptions = new Map<string, StripeSubscription>();
  const customers = new Map<string, { email: string | null; idempotencyKey: string; metadata: Readonly<Record<string, string>> }>();
  const meterEvents: NewMeterEvent[] = [];
  const portalSessions: { customer: string; returnUrl: string }[] = [];
  const calls: string[] = [];
  const down = { value: false };
  const pageSize = { value: 100 };
  let counter = 0;
  const next = (prefix: string) => `${prefix}_${++counter}`;

  const call = <A>(name: string, f: () => A) =>
    Effect.suspend(() => {
      calls.push(name);
      if (down.value) return Effect.fail(new StripeError({ status: 500, code: null, message: "Stripe is down" }));
      return Effect.sync(f);
    });

  const addSubscription = (linkId: string, status: string, customer = "cus_unknown", trialDays: number | null = null) => {
    const start = now();
    const subscription: StripeSubscription = {
      id: next("sub"),
      status,
      customer,
      metadata: { link_id: linkId },
      cancel_at_period_end: false,
      trial_end: trialDays ? start + trialDays * 86_400 : null,
      current_period_start: start,
      current_period_end: start + (trialDays ?? 30) * 86_400,
    };
    subscriptions.set(subscription.id, subscription);
    return subscription;
  };

  const layer = Layer.succeed(Stripe, {
    createCustomer: ({ email, metadata }, idempotencyKey) =>
      call(`createCustomer ${idempotencyKey}`, () => {
        for (const [id, customer] of customers) if (customer.idempotencyKey === idempotencyKey) return { id };
        const id = next("cus");
        customers.set(id, { email, idempotencyKey, metadata });
        return { id };
      }),
    createCheckoutSession: (params) =>
      call("createCheckoutSession", () => {
        const id = next("cs_test");
        const session: FakeSession = {
          ...params,
          id,
          status: "open",
          url: `https://checkout.stripe.test/${id}`,
          client_reference_id: params.linkId,
          subscription: null,
        };
        sessions.set(id, session);
        return session;
      }),
    getCheckoutSession: (id) =>
      call(`getCheckoutSession ${id}`, () => {
        const session = sessions.get(id);
        if (!session) throw new Error(`no session ${id}`);
        // Stripe expires sessions on its own once expires_at passes.
        if (session.status === "open" && session.expiresAt <= now()) {
          const expired: FakeSession = { ...session, status: "expired", url: null };
          sessions.set(id, expired);
          return expired;
        }
        return session;
      }),
    expireCheckoutSession: (id) =>
      call(`expireCheckoutSession ${id}`, () => {
        const session = sessions.get(id);
        if (session?.status === "open") sessions.set(id, { ...session, status: "expired", url: null });
      }),
    getSubscription: (id) => call(`getSubscription ${id}`, () => subscriptions.get(id) ?? null),
    cancelSubscription: (id) =>
      call(`cancelSubscription ${id}`, () => {
        const subscription = subscriptions.get(id);
        if (subscription) subscriptions.set(id, { ...subscription, status: "canceled" });
      }),
    cancelAtPeriodEnd: (id) =>
      call(`cancelAtPeriodEnd ${id}`, () => {
        const subscription = subscriptions.get(id);
        if (subscription) subscriptions.set(id, { ...subscription, cancel_at_period_end: true });
      }),
    listSubscriptions: (startingAfter) =>
      call(`listSubscriptions ${startingAfter ?? ""}`.trim(), () => {
        const all = [...subscriptions.values()];
        const start = startingAfter ? all.findIndex((item) => item.id === startingAfter) + 1 : 0;
        const data = all.slice(start, start + pageSize.value);
        return { data, hasMore: start + data.length < all.length };
      }),
    createPortalSession: ({ customer, returnUrl }) =>
      call(`createPortalSession ${customer}`, () => {
        portalSessions.push({ customer, returnUrl });
        return { url: `https://billing.stripe.test/${customer}` };
      }),
    reportMeterEvent: (params) =>
      call("reportMeterEvent", () => {
        meterEvents.push(params);
      }),
  });

  return {
    layer,
    sessions,
    subscriptions,
    customers,
    meterEvents,
    portalSessions,
    calls,
    down,
    pageSize,
    complete(sessionId, status) {
      const session = sessions.get(sessionId);
      if (!session) throw new Error(`no session ${sessionId}`);
      const subscription = addSubscription(session.linkId, status ?? (session.trialDays ? "trialing" : "active"), session.customer, session.trialDays);
      sessions.set(sessionId, { ...session, status: "complete", url: null, subscription: subscription.id });
      return subscription;
    },
    addSubscription: (linkId, status) => addSubscription(linkId, status),
    setStatus(subscriptionId, status) {
      const subscription = subscriptions.get(subscriptionId);
      if (!subscription) throw new Error(`no subscription ${subscriptionId}`);
      subscriptions.set(subscriptionId, { ...subscription, status });
    },
    setPeriod(subscriptionId, start, end) {
      const subscription = subscriptions.get(subscriptionId);
      if (!subscription) throw new Error(`no subscription ${subscriptionId}`);
      subscriptions.set(subscriptionId, { ...subscription, current_period_start: start, current_period_end: end });
    },
  };
}
