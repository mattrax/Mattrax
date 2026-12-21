/**
 * A small Stripe client over fetch, as an Effect service, plus webhook
 * signature verification. Only the calls billing needs are here. Tests use
 * an in-memory fake (see stripe.fake.ts).
 */
import { Context, Data, Effect, Layer } from "effect";

/** Pinned so a Stripe account upgrade cannot change response shapes under us. */
export const STRIPE_API_VERSION = "2026-12-16.endive";
const STRIPE_API = "https://api.stripe.com";

export class StripeError extends Data.TaggedError("StripeError")<{
  readonly status: number | null;
  readonly code: string | null;
  readonly message: string;
}> {}

export type SubscriptionStatus =
  | "incomplete"
  | "incomplete_expired"
  | "trialing"
  | "active"
  | "past_due"
  | "canceled"
  | "unpaid"
  | "paused"
  | (string & {});

export interface StripeSubscription {
  readonly id: string;
  readonly status: SubscriptionStatus;
  readonly customer: string;
  readonly metadata: Record<string, string>;
  readonly cancel_at_period_end: boolean;
  readonly trial_end: number | null;
  /** Read from the first item: newer API versions keep the period there. */
  readonly current_period_start: number | null;
  readonly current_period_end: number | null;
}

export interface StripeCheckoutSession {
  readonly id: string;
  readonly status: "open" | "complete" | "expired" | (string & {});
  readonly url: string | null;
  readonly client_reference_id: string | null;
  readonly subscription: string | null;
}

export interface NewCheckoutSession {
  readonly customer: string;
  readonly price: string;
  readonly linkId: string;
  /** Quantity for a per-unit price; null omits it for a metered price. */
  readonly quantity: number | null;
  /** Days free before the first charge, or null for none. */
  readonly trialDays: number | null;
  readonly expiresAt: number;
  readonly successUrl: string;
  readonly cancelUrl: string;
}

export interface NewCustomer {
  /** Null for hosted Cloud tenants, which have no Services account. */
  readonly email: string | null;
  readonly metadata: Readonly<Record<string, string>>;
}

export interface NewMeterEvent {
  readonly event_name: string;
  readonly payload: {
    readonly stripe_customer_id: string;
    readonly value: number;
  };
  readonly identifier: string;
  readonly timestamp: number;
}

export interface StripeShape {
  readonly createCustomer: (
    params: NewCustomer,
    idempotencyKey: string,
  ) => Effect.Effect<{ readonly id: string }, StripeError>;
  readonly createCheckoutSession: (params: NewCheckoutSession) => Effect.Effect<StripeCheckoutSession, StripeError>;
  readonly getCheckoutSession: (id: string) => Effect.Effect<StripeCheckoutSession, StripeError>;
  readonly expireCheckoutSession: (id: string) => Effect.Effect<void, StripeError>;
  readonly getSubscription: (id: string) => Effect.Effect<StripeSubscription | null, StripeError>;
  /** Cancel at once, for duplicate and orphaned subscriptions. */
  readonly cancelSubscription: (id: string) => Effect.Effect<void, StripeError>;
  readonly cancelAtPeriodEnd: (id: string) => Effect.Effect<void, StripeError>;
  readonly listSubscriptions: (
    startingAfter: string | null,
  ) => Effect.Effect<{ readonly data: readonly StripeSubscription[]; readonly hasMore: boolean }, StripeError>;
  readonly createPortalSession: (params: {
    readonly customer: string;
    readonly returnUrl: string;
  }) => Effect.Effect<{ readonly url: string }, StripeError>;
  readonly reportMeterEvent: (params: NewMeterEvent) => Effect.Effect<void, StripeError>;
}

export class Stripe extends Context.Service<Stripe, StripeShape>()("mattrax/services/Stripe") {
  static readonly layerFetch = (apiKey: string) => Layer.succeed(Stripe, makeFetchClient(apiKey));
}

type Params = { readonly [key: string]: string | number | boolean | null | undefined | Params | readonly (string | Params)[] };

/** Stripe's form encoding: nested objects as `a[b]=c`, arrays as `a[0]=c`. */
export function formEncode(params: Params): string {
  const out = new URLSearchParams();
  const add = (prefix: string, value: Params[string]) => {
    if (value === null || value === undefined) return;
    if (Array.isArray(value)) {
      const items = value as readonly (string | Params)[];
      items.forEach((item, index) => add(`${prefix}[${index}]`, item));
    } else if (typeof value === "object") {
      for (const [key, child] of Object.entries(value as Params)) add(prefix ? `${prefix}[${key}]` : key, child);
    } else out.append(prefix, String(value));
  };
  add("", params);
  return out.toString();
}

interface StripeRawSubscription {
  readonly id: string;
  readonly status: string;
  readonly customer: string | { readonly id: string } | null;
  readonly metadata?: Record<string, string> | null;
  readonly cancel_at_period_end?: boolean | null;
  readonly trial_end?: number | null;
  readonly current_period_start?: number | null;
  readonly current_period_end?: number | null;
  readonly items?: {
    readonly data?: readonly {
      readonly current_period_start?: number | null;
      readonly current_period_end?: number | null;
    }[];
  } | null;
}

interface StripeRawSubscriptionList {
  readonly data: readonly StripeRawSubscription[];
  readonly has_more?: boolean;
}

interface StripeRawCheckoutSession {
  readonly id: string;
  readonly status: string;
  readonly url?: string | null;
  readonly client_reference_id?: string | null;
  readonly subscription?: string | { readonly id: string } | null;
}

interface StripeErrorBody {
  readonly error?: { readonly code?: string | null; readonly message?: string | null } | null;
}

function subscriptionFrom(raw: StripeRawSubscription): StripeSubscription {
  const item = raw.items?.data?.[0];
  return {
    id: raw.id,
    status: raw.status,
    customer: typeof raw.customer === "string" ? raw.customer : (raw.customer?.id ?? ""),
    metadata: raw.metadata ?? {},
    cancel_at_period_end: Boolean(raw.cancel_at_period_end),
    trial_end: raw.trial_end ?? null,
    current_period_start: item?.current_period_start ?? raw.current_period_start ?? null,
    current_period_end: item?.current_period_end ?? raw.current_period_end ?? null,
  };
}

function sessionFrom(raw: StripeRawCheckoutSession): StripeCheckoutSession {
  return {
    id: raw.id,
    status: raw.status,
    url: raw.url ?? null,
    client_reference_id: raw.client_reference_id ?? null,
    subscription: typeof raw.subscription === "string" ? raw.subscription : (raw.subscription?.id ?? null),
  };
}

function makeFetchClient(apiKey: string): StripeShape {
  const call = <T = unknown>(
    method: "GET" | "POST" | "DELETE",
    path: string,
    params?: Params,
    idempotencyKey?: string,
  ) =>
    Effect.tryPromise({
      try: async (): Promise<T> => {
        const query = method === "GET" && params ? `?${formEncode(params)}` : "";
        const headers: Record<string, string> = {
          authorization: `Bearer ${apiKey}`,
          "stripe-version": STRIPE_API_VERSION,
        };
        if (method === "POST") headers["content-type"] = "application/x-www-form-urlencoded";
        if (idempotencyKey) headers["idempotency-key"] = idempotencyKey;
        const init: RequestInit = { method, headers };
        if (method === "POST") init.body = formEncode(params ?? {});
        const response = await fetch(`${STRIPE_API}${path}${query}`, init);
        const body = await response.json<unknown>().catch(() => null);
        if (!response.ok) {
          const errorBody = body as StripeErrorBody | null;
          throw new StripeError({
            status: response.status,
            code: errorBody?.error?.code ?? null,
            message: errorBody?.error?.message ?? `Stripe returned ${response.status}`,
          });
        }
        return body as T;
      },
      catch: (cause) =>
        cause instanceof StripeError ? cause : new StripeError({ status: null, code: null, message: String(cause) }),
    });

  return {
    createCustomer: ({ email, metadata }, idempotencyKey) =>
      call<{ id: string }>(
        "POST",
        "/v1/customers",
        { email: email ?? undefined, metadata: { ...metadata } },
        idempotencyKey,
      ).pipe(Effect.map((raw) => ({ id: raw.id }))),
    createCheckoutSession: (params) =>
      call<StripeRawCheckoutSession>("POST", "/v1/checkout/sessions", {
        mode: "subscription",
        customer: params.customer,
        client_reference_id: params.linkId,
        line_items: [
          params.quantity === null ? { price: params.price } : { price: params.price, quantity: params.quantity },
        ],
        subscription_data: {
          metadata: { link_id: params.linkId },
          trial_period_days: params.trialDays ?? undefined,
        },
        allow_promotion_codes: true,
        expires_at: params.expiresAt,
        success_url: params.successUrl,
        cancel_url: params.cancelUrl,
      }).pipe(Effect.map(sessionFrom)),
    getCheckoutSession: (id) =>
      call<StripeRawCheckoutSession>("GET", `/v1/checkout/sessions/${encodeURIComponent(id)}`).pipe(Effect.map(sessionFrom)),
    expireCheckoutSession: (id) =>
      call("POST", `/v1/checkout/sessions/${encodeURIComponent(id)}/expire`).pipe(
        Effect.asVoid,
        // Already complete or expired: nothing left to expire.
        Effect.catchIf((error) => error.status === 400, () => Effect.void),
      ),
    getSubscription: (id) =>
      call<StripeRawSubscription>("GET", `/v1/subscriptions/${encodeURIComponent(id)}`).pipe(
        Effect.map(subscriptionFrom),
        Effect.catchIf(
          (error) => error.status === 404,
          () => Effect.succeed(null),
        ),
      ),
    cancelSubscription: (id) =>
      call("DELETE", `/v1/subscriptions/${encodeURIComponent(id)}`).pipe(
        Effect.asVoid,
        // Already canceled.
        Effect.catchIf((error) => error.status === 404 || error.status === 400, () => Effect.void),
      ),
    cancelAtPeriodEnd: (id) =>
      call("POST", `/v1/subscriptions/${encodeURIComponent(id)}`, { cancel_at_period_end: true }).pipe(
        Effect.asVoid,
        Effect.catchIf((error) => error.status === 404 || error.status === 400, () => Effect.void),
      ),
    listSubscriptions: (startingAfter) =>
      call<StripeRawSubscriptionList>("GET", "/v1/subscriptions", {
        status: "all",
        limit: 100,
        starting_after: startingAfter ?? undefined,
      }).pipe(
        Effect.map((raw) => ({ data: raw.data.map(subscriptionFrom), hasMore: Boolean(raw.has_more) })),
      ),
    createPortalSession: ({ customer, returnUrl }) =>
      call<{ url: string }>("POST", "/v1/billing_portal/sessions", { customer, return_url: returnUrl }).pipe(
        Effect.map((raw) => ({ url: raw.url })),
      ),
    reportMeterEvent: (params) =>
      call("POST", "/v1/billing/meter_events", {
        event_name: params.event_name,
        payload: params.payload,
        identifier: params.identifier,
        timestamp: params.timestamp,
      }).pipe(Effect.asVoid),
  };
}

/** Stripe's default tolerance for webhook timestamps. */
export const WEBHOOK_TOLERANCE_SECONDS = 5 * 60;

/**
 * Verify a `Stripe-Signature` header: HMAC-SHA256 of `<t>.<payload>` with the
 * endpoint secret, in any `v1` entry, with `t` within 5 minutes of now.
 */
export async function verifyStripeSignature(
  payload: string,
  header: string | undefined,
  secret: string,
  now: number,
): Promise<boolean> {
  if (!header || !secret) return false;
  let timestamp: number | null = null;
  const signatures: string[] = [];
  for (const part of header.split(",")) {
    const [key, value] = part.split("=", 2).map((item) => item.trim());
    if (key === "t" && value && /^\d+$/.test(value)) timestamp = Number(value);
    else if (key === "v1" && value && /^[0-9a-f]{64}$/.test(value)) signatures.push(value);
  }
  if (timestamp === null || signatures.length === 0) return false;
  if (Math.abs(now - timestamp) > WEBHOOK_TOLERANCE_SECONDS) return false;
  const key = await crypto.subtle.importKey("raw", new TextEncoder().encode(secret), { name: "HMAC", hash: "SHA-256" }, false, [
    "verify",
  ]);
  const message = new TextEncoder().encode(`${timestamp}.${payload}`);
  for (const signature of signatures) {
    const pairs = signature.match(/../g) ?? [];
    const bytes = Uint8Array.from(pairs, (pair) => Number.parseInt(pair, 16));
    // crypto.subtle.verify compares in constant time.
    if (await crypto.subtle.verify("HMAC", key, bytes, message)) return true;
  }
  return false;
}