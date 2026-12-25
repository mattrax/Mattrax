import { Effect } from "effect";
import Stripe from "stripe";
import type { ApiError } from "./api";
import { BadRequest, Forbidden } from "./api";
import { notFound, nowSeconds, servicesUnavailable } from "./common";
import { FREE_DEVICES_PER_TENANT, LIVE_SUBSCRIPTION_STATUSES } from "./constants";
import { Connections } from "./connections";
import { ServicesConfig } from "./platform";
import type { Limits } from "./protocol";
import { isKeyId } from "./signing";
import { StripeClient, stripePriceIds } from "./stripe";
import { TenantStore } from "./tenant-store";
import type { BillingRow } from "./tenant-store";
import { askAccess } from "./tenants";
import type { Account } from "./tokens";
import { parseTenantId } from "./tokens";

export const METER_EVENT_NAME = "mattrax_cloud_active_devices";
export const BILLING_PERMISSION = "billing:manage";
export const UNREACHABLE_MESSAGE = "Mattrax Cloud Services couldn't reach your server, try again.";
export const TRIAL_DAYS = 30;
export const STRIPE_WEBHOOK_EVENTS = [
  "checkout.session.completed",
  "customer.subscription.created",
  "customer.subscription.updated",
  "customer.subscription.deleted",
] as const;

export type BillingAction = "checkout" | "portal";

export const isLive = (status: string | null) => status !== null && LIVE_SUBSCRIPTION_STATUSES.includes(status);

export const limitsFor = (hosted: boolean, version: number, subscribed: readonly string[]): Limits =>
  hosted ? { version, limit: FREE_DEVICES_PER_TENANT, exempt: [...subscribed] } : { version, limit: null, exempt: [] };

export const limitFor = (limits: Limits, tenantId: string): number | null => (limits.limit !== null && !limits.exempt.includes(tenantId) ? limits.limit : null);

export const billableDevices = (activeDevices: number) => Math.max(0, activeDevices - FREE_DEVICES_PER_TENANT);

export const isHosted = (keyId: string) => Effect.map(ServicesConfig, (config) => config.hostedServerKeys.includes(keyId));

const stripeFailed = (error: unknown) =>
  Effect.logWarning("A Stripe call failed", error).pipe(Effect.andThen(Effect.fail(servicesUnavailable("Stripe is having an issue, try again."))));

const stripe = <A>(run: (client: Stripe) => Promise<A>) => StripeClient.call(run).pipe(Effect.catch(stripeFailed));

export const serverLimits = (keyId: string) =>
  Effect.gen(function* () {
    const store = yield* TenantStore;
    const hosted = yield* isHosted(keyId);
    const state = yield* store.limitsState(keyId, hosted);
    return limitsFor(hosted, state?.limits_version ?? 0, state?.subscribed ?? []);
  });

export const pushLimits = (keyId: string) =>
  Effect.gen(function* () {
    if (!(yield* isHosted(keyId))) return;
    const connections = yield* Connections;
    yield* connections.request(keyId, { type: "limits", body: yield* serverLimits(keyId) });
  }).pipe(Effect.catchTag("ServerRequestFailed", (error) => Effect.logInfo("Could not send limits", { keyId, error: error.error })));

const byCreated = (a: Stripe.Subscription, b: Stripe.Subscription) => a.created - b.created || a.id.localeCompare(b.id);

export const syncTenantBilling = (row: BillingRow, options: { readonly cancelAll?: boolean } = {}) =>
  Effect.gen(function* () {
    const customer = row.stripe_customer_id;
    const store = yield* TenantStore;
    const listed = (yield* stripe((client) => client.subscriptions.list({ customer, status: "all", limit: 100 }))).data.toSorted(byCreated);
    const current = listed.find((subscription) => subscription.id === row.stripe_subscription_id);
    const live = listed.filter((subscription) => isLive(subscription.status));
    const kept = options.cancelAll ? undefined : current && isLive(current.status) ? current : live[0];
    const cancelled = new Map<string, Stripe.Subscription>();
    for (const extra of live) {
      if (extra === kept) continue;
      cancelled.set(extra.id, yield* stripe((client) => client.subscriptions.cancel(extra.id)));
      yield* Effect.logWarning(options.cancelAll ? "Cancelled a purged tenant's Stripe subscription" : "Cancelled a duplicate Stripe subscription", {
        tenant: row.tenant_id,
        subscription: extra.id,
      });
    }
    const shown = kept ?? current ?? listed.at(-1);
    const final = shown ? (cancelled.get(shown.id) ?? shown) : undefined;
    const status = final?.status ?? null;
    const id = final?.id ?? null;
    const changed = id !== row.stripe_subscription_id || status !== row.subscription_status;
    if (changed) yield* store.setSubscription(row.server_key, row.tenant_id, id, status, yield* nowSeconds);
    return { status, changed };
  });

export interface BillingSession {
  readonly kind: BillingAction;
  readonly url: string;
}

const tenantCustomer = (keyId: string, tenantId: string, name: string) =>
  Effect.gen(function* () {
    const store = yield* TenantStore;
    const existing = yield* store.billing(keyId, tenantId);
    if (existing) return existing;
    const created = yield* stripe((client) => client.customers.create({ name, metadata: { server_key: keyId, tenant_id: tenantId } }));
    yield* store.addCustomer(keyId, tenantId, created.id, yield* nowSeconds);
    const stored = yield* store.billing(keyId, tenantId);
    if (stored?.stripe_customer_id !== created.id) yield* stripe((client) => client.customers.del(created.id));
    return stored ?? (yield* servicesUnavailable());
  });

export const billingPermitted = (account: Account, keyId: string, tenantId: string) =>
  Effect.gen(function* () {
    const answer = yield* askAccess(keyId, account).pipe(
      Effect.catchTag("ServerRequestFailed", (error) => Effect.logInfo("A server did not answer access for billing", { keyId, error: error.error }).pipe(Effect.as(null))),
    );
    if (answer === null) return yield* servicesUnavailable(UNREACHABLE_MESSAGE);
    const tenant = answer.tenants.find((entry) => entry.tenant_id === tenantId);
    if (!tenant?.permissions.includes(BILLING_PERMISSION)) {
      return yield* new Forbidden({ code: "not_allowed", message: "You need the billing:manage permission on this tenant to manage its billing." });
    }
    return tenant;
  });

export const startBilling = (account: Account, server: string, tenant: string) =>
  Effect.gen(function* () {
    const tenantId = parseTenantId(tenant);
    if (!isKeyId(server) || !tenantId) return yield* notFound();
    if (!(yield* isHosted(server))) {
      return yield* new Forbidden({ code: "not_billed", message: "Only tenants hosted on Mattrax Cloud are billed." });
    }
    const store = yield* TenantStore;
    if (!(yield* store.server(server))) return yield* notFound();
    const permitted = yield* billingPermitted(account, server, tenantId);
    const row = yield* tenantCustomer(server, tenantId, permitted.name);
    const synced = yield* syncTenantBilling(row);
    if (synced.changed) yield* pushLimits(server);
    const action: BillingAction = isLive(synced.status) ? "portal" : "checkout";
    const config = yield* ServicesConfig;
    const returnUrl = `${config.publicUrl}/services/t/${encodeURIComponent(server)}/${encodeURIComponent(tenantId)}`;
    const customer = row.stripe_customer_id;
    if (action === "portal") {
      const portal = yield* stripe((client) => client.billingPortal.sessions.create({ customer, return_url: returnUrl }));
      return { kind: action, url: portal.url } satisfies BillingSession;
    }
    const current = (yield* store.billing(server, tenantId)) ?? row;
    const prices = yield* stripe((client) => stripePriceIds(client));
    const metadata = { server_key: server, tenant_id: tenantId };
    const session = yield* stripe((client) =>
      client.checkout.sessions.create({
        mode: "subscription",
        customer,
        line_items: [{ price: prices.cloudDevice }],
        billing_address_collection: "required",
        allow_promotion_codes: true,
        customer_update: { address: "auto", name: "auto" },
        metadata,
        subscription_data: { metadata, ...(current.stripe_subscription_id === null ? { trial_period_days: TRIAL_DAYS } : null) },
        success_url: returnUrl,
        cancel_url: returnUrl,
      }),
    );
    if (!session.url) return yield* servicesUnavailable("Stripe did not return a Checkout link, try again.");
    return { kind: action, url: session.url } satisfies BillingSession;
  }) satisfies Effect.Effect<BillingSession, ApiError, unknown>;

const idOf = (value: string | { readonly id: string } | null) => (value === null ? null : typeof value === "string" ? value : value.id);

export const handleStripeWebhook = (payload: string, signature: string | undefined) =>
  Effect.gen(function* () {
    const config = yield* ServicesConfig;
    const event = yield* Effect.tryPromise(() =>
      Stripe.webhooks.constructEventAsync(payload, signature ?? "", config.stripeWebhookSecret, undefined, Stripe.createSubtleCryptoProvider()),
    ).pipe(Effect.mapError(() => new BadRequest({ code: "invalid_signature", message: "The Stripe signature is missing or wrong." })));
    if (!(STRIPE_WEBHOOK_EVENTS as readonly string[]).includes(event.type)) return { received: true };
    const object = event.data.object as Stripe.Subscription | Stripe.Checkout.Session;
    const customer = idOf(object.customer ?? null);
    const store = yield* TenantStore;
    const row = customer ? yield* store.billingByCustomer(customer) : null;
    if (!row) {
      yield* Effect.logInfo("A Stripe event names no known tenant", { event: event.id, customer });
      return { received: true };
    }
    yield* syncTenantBilling(row);
    yield* pushLimits(row.server_key);
    return { received: true };
  });

export const endTenantBilling = (keyId: string, tenantId: string) =>
  Effect.gen(function* () {
    const store = yield* TenantStore;
    const row = yield* store.billing(keyId, tenantId);
    if (!row) return;
    const synced = yield* syncTenantBilling(row, { cancelAll: true });
    if (synced.changed) yield* pushLimits(keyId);
  });

export const resyncBilling = Effect.gen(function* () {
  const store = yield* TenantStore;
  const changed = new Set<string>();
  for (const row of yield* store.billedTenants()) {
    const synced = yield* syncTenantBilling(row).pipe(
      Effect.catch((error) => Effect.logWarning("Could not resync a tenant's Stripe subscription", error).pipe(Effect.as(null))),
    );
    if (synced?.changed) changed.add(row.server_key);
  }
  for (const keyId of changed) yield* pushLimits(keyId);
});

export const meterDate = (now: number) => new Date(now * 1000).toISOString().slice(0, 10);

export const reportUsage = Effect.gen(function* () {
  const store = yield* TenantStore;
  const connections = yield* Connections;
  const now = yield* nowSeconds;
  for (const server of yield* store.servers()) {
    if (!(yield* isHosted(server.key_id))) continue;
    const usage = yield* connections.request(server.key_id, { type: "usage", body: {} }).pipe(
      Effect.catchTag("ServerRequestFailed", (error) => Effect.logWarning("Could not read a hosted server's usage", error.error).pipe(Effect.as(null))),
    );
    if (usage === null) continue;
    const subscribed = (yield* store.billingOf(server.key_id)).filter((row) => isLive(row.subscription_status));
    const reported = new Map(usage.tenants.map((entry) => [entry.tenant_id, entry.active_devices]));
    for (const row of subscribed) {
      const activeDevices = reported.get(row.tenant_id);
      if (activeDevices === undefined) {
        yield* Effect.logWarning("A subscribed tenant is missing from its server's usage", { server: server.key_id, tenant: row.tenant_id, subscription: row.stripe_subscription_id });
        continue;
      }
      const customer = row.stripe_customer_id;
      yield* StripeClient.call((client) =>
        client.billing.meterEvents.create({
          event_name: METER_EVENT_NAME,
          identifier: `${customer}:${meterDate(now)}`,
          payload: { stripe_customer_id: customer, value: String(billableDevices(activeDevices)) },
        }),
      ).pipe(Effect.catch((error) => Effect.logWarning("Could not report hosted device usage", error)));
    }
  }
});
