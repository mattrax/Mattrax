import { Effect } from "effect";
import Stripe from "stripe";
import type { ApiError } from "./api";
import { BadRequest, Forbidden } from "./api";
import { notFound, nowSeconds, servicesUnavailable } from "./common";
import { FREE_DEVICES_PER_TENANT } from "./constants";
import { Connections } from "./connections";
import type { MattraxAccount } from "./matching";
import { ServicesConfig } from "./platform";
import type { TenantLimit } from "./protocol";
import { isKeyId } from "./signing";
import { StripeClient, stripePriceIds } from "./stripe";
import { TenantStore } from "./tenant-store";
import type { TenantRow } from "./tenant-store";
import { parseTenantId } from "./tokens";

export const METER_EVENT_NAME = "mattrax_cloud_active_devices";
export const LIVE_SUBSCRIPTION_STATUSES = ["active", "trialing", "past_due"];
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

export const BILLING_ACTION_NAMES: Record<BillingAction, string> = {
  checkout: "billing.checkout",
  portal: "billing.portal",
};

export const isLive = (status: string | null) => status !== null && LIVE_SUBSCRIPTION_STATUSES.includes(status);

export const enrollmentLimit = (hosted: boolean, subscribed: boolean): number | null => (hosted && !subscribed ? FREE_DEVICES_PER_TENANT : null);

export const billableDevices = (activeDevices: number) => Math.max(0, activeDevices - FREE_DEVICES_PER_TENANT);

export const isHosted = (keyId: string) => Effect.map(ServicesConfig, (config) => config.hostedServerKeys.includes(keyId));

const stripeFailed = (error: unknown) =>
  Effect.logWarning("A Stripe call failed", error).pipe(Effect.andThen(Effect.fail(servicesUnavailable("Stripe is having an issue, try again."))));

const stripe = <A>(run: (client: Stripe) => Promise<A>) => StripeClient.call(run).pipe(Effect.catch(stripeFailed));

export const tenantLimit = (keyId: string, tenantId: string) =>
  Effect.gen(function* () {
    const store = yield* TenantStore;
    const tenant = yield* store.tenant(keyId, tenantId);
    return enrollmentLimit(yield* isHosted(keyId), isLive(tenant?.subscription_status ?? null));
  });

const limitOf = (tenant: TenantRow): TenantLimit => ({
  tenant_id: tenant.tenant_id,
  limit: enrollmentLimit(true, isLive(tenant.subscription_status)),
  version: tenant.limit_version,
});

export const hostedLimit = (keyId: string, tenantId: string) =>
  Effect.gen(function* () {
    if (!(yield* isHosted(keyId))) return null;
    const store = yield* TenantStore;
    const tenant = yield* store.tenant(keyId, tenantId);
    return tenant && !tenant.deleted ? limitOf(tenant) : null;
  });

export const hostedLimits = (keyId: string) =>
  Effect.gen(function* () {
    if (!(yield* isHosted(keyId))) return [];
    const store = yield* TenantStore;
    return (yield* store.tenantsOf(keyId)).filter((tenant) => !tenant.deleted).map(limitOf);
  });

export const pushLimit = (keyId: string, tenantId: string) =>
  Effect.gen(function* () {
    const limit = yield* hostedLimit(keyId, tenantId);
    if (!limit) return;
    const connections = yield* Connections;
    yield* connections.request(keyId, { type: "set_limit", body: limit });
  }).pipe(Effect.catchTag("ServerRequestFailed", (error) => Effect.logInfo("Could not send set_limit", { keyId, tenantId, error: error.error })));

const byCreated = (a: Stripe.Subscription, b: Stripe.Subscription) => a.created - b.created || a.id.localeCompare(b.id);

export const syncTenantBilling = (tenant: TenantRow) =>
  Effect.gen(function* () {
    const customer = tenant.stripe_customer_id;
    if (!customer) return { status: tenant.subscription_status, changed: false };
    const store = yield* TenantStore;
    const listed = (yield* stripe((client) => client.subscriptions.list({ customer, status: "all", limit: 100 }))).data.toSorted(byCreated);
    const current = listed.find((subscription) => subscription.id === tenant.stripe_subscription_id);
    const live = listed.filter((subscription) => isLive(subscription.status));
    const kept = tenant.purged ? undefined : current && isLive(current.status) ? current : live[0];
    const cancelled = new Map<string, Stripe.Subscription>();
    for (const extra of live) {
      if (extra === kept) continue;
      cancelled.set(extra.id, yield* stripe((client) => client.subscriptions.cancel(extra.id)));
      yield* Effect.logWarning(tenant.purged ? "Cancelled a purged tenant's Stripe subscription" : "Cancelled a duplicate Stripe subscription", {
        tenant: tenant.tenant_id,
        subscription: extra.id,
      });
    }
    const shown = kept ?? current ?? listed.at(-1);
    const final = shown ? (cancelled.get(shown.id) ?? shown) : undefined;
    const status = final?.status ?? null;
    const id = final?.id ?? null;
    const changed = id !== tenant.stripe_subscription_id || status !== tenant.subscription_status;
    if (changed) yield* store.setSubscription(tenant.server_key, tenant.tenant_id, id, status);
    return { status, changed };
  });

export type BillingDecision = "allowed" | "refused" | "unreachable";

export const authorizeBilling = <E, R>(input: {
  readonly account: MattraxAccount;
  readonly keyId: string;
  readonly tenantId: string;
  readonly action: BillingAction;
  readonly idToken: (audience: string) => Effect.Effect<string, E, R>;
}) =>
  Effect.gen(function* () {
    if (!(yield* isHosted(input.keyId))) return "refused";
    const store = yield* TenantStore;
    const connections = yield* Connections;
    if (!(yield* store.tenant(input.keyId, input.tenantId))) return "refused";
    const server = yield* store.server(input.keyId);
    const fallback = Effect.map(store.permissionsOn(input.account, input.keyId, input.tenantId), (permissions) => permissions.includes(BILLING_PERMISSION));
    if (!server?.origin) return (yield* fallback) ? "allowed" : "refused";
    const idToken = yield* input.idToken(server.origin);
    const answer = yield* connections
      .request(input.keyId, {
        type: "authorize",
        body: { id_token: idToken, tenant_id: input.tenantId, permission: BILLING_PERMISSION, action: BILLING_ACTION_NAMES[input.action] },
      })
      .pipe(
        Effect.map((reply): boolean | null => reply.allowed),
        Effect.catchTag("ServerRequestFailed", (error) => (error.notConnected ? fallback : Effect.succeed(null))),
      );
    if (answer === null) return "unreachable";
    return answer ? "allowed" : "refused";
  });

export interface BillingSession {
  readonly kind: BillingAction;
  readonly url: string;
}

const tenantCustomer = (tenant: TenantRow) =>
  Effect.gen(function* () {
    if (tenant.stripe_customer_id) return tenant.stripe_customer_id;
    const store = yield* TenantStore;
    const created = yield* stripe((client) =>
      client.customers.create({ name: tenant.name, metadata: { server_key: tenant.server_key, tenant_id: tenant.tenant_id } }),
    );
    yield* store.setCustomer(tenant.server_key, tenant.tenant_id, created.id);
    const stored = (yield* store.tenant(tenant.server_key, tenant.tenant_id))?.stripe_customer_id ?? created.id;
    if (stored !== created.id) yield* stripe((client) => client.customers.del(created.id));
    return stored;
  });

export const startBilling = <E, R>(account: MattraxAccount, server: string, tenant: string, idToken: (audience: string) => Effect.Effect<string, E, R>) =>
  Effect.gen(function* () {
    const tenantId = parseTenantId(tenant);
    if (!isKeyId(server) || !tenantId) return yield* notFound();
    const store = yield* TenantStore;
    const row = yield* store.tenant(server, tenantId);
    if (!row) return yield* notFound();
    if (!(yield* isHosted(server))) {
      return yield* new Forbidden({ code: "not_billed", message: "Only tenants hosted on Mattrax Cloud are billed." });
    }
    const authorize = (action: BillingAction) =>
      Effect.gen(function* () {
        const decision = yield* authorizeBilling({ account, keyId: server, tenantId, action, idToken });
        if (decision === "unreachable") return yield* servicesUnavailable(UNREACHABLE_MESSAGE);
        if (decision === "refused") {
          return yield* new Forbidden({ code: "not_allowed", message: "You need the billing:manage permission on this tenant to manage its billing." });
        }
      });
    const stored: BillingAction = isLive(row.subscription_status) ? "portal" : "checkout";
    yield* authorize(stored);
    const synced = yield* syncTenantBilling((yield* store.tenant(server, tenantId)) ?? row);
    if (synced.changed) yield* pushLimit(server, tenantId);
    const action: BillingAction = isLive(synced.status) ? "portal" : "checkout";
    if (action !== stored) yield* authorize(action);
    const config = yield* ServicesConfig;
    const returnUrl = `${config.publicUrl}/services/t/${encodeURIComponent(server)}/${encodeURIComponent(tenantId)}`;
    const current = (yield* store.tenant(server, tenantId)) ?? row;
    const customer = yield* tenantCustomer(current);
    if (action === "portal") {
      const portal = yield* stripe((client) => client.billingPortal.sessions.create({ customer, return_url: returnUrl }));
      return { kind: action, url: portal.url } satisfies BillingSession;
    }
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
  }) satisfies Effect.Effect<BillingSession, ApiError | E, unknown>;

const subscriptionTenant = (customer: string | null, metadata: Stripe.Metadata | null) =>
  Effect.gen(function* () {
    const store = yield* TenantStore;
    const byCustomer = customer ? yield* store.tenantByCustomer(customer) : null;
    if (byCustomer) return byCustomer;
    const keyId = metadata?.server_key;
    const tenantId = metadata?.tenant_id;
    if (!keyId || !tenantId) return null;
    const tenant = yield* store.tenant(keyId, tenantId);
    if (!tenant || !customer) return tenant;
    if (tenant.stripe_customer_id === null) yield* store.setCustomer(keyId, tenantId, customer);
    return yield* store.tenant(keyId, tenantId);
  });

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
    const tenant = yield* subscriptionTenant(customer, object.metadata);
    if (!tenant) {
      yield* Effect.logInfo("A Stripe event names no known tenant", { event: event.id, customer });
      return { received: true };
    }
    yield* syncTenantBilling(tenant);
    yield* pushLimit(tenant.server_key, tenant.tenant_id);
    return { received: true };
  });

export const endPurgedBilling = (keyId: string, tenantIds: readonly string[]) =>
  Effect.gen(function* () {
    const store = yield* TenantStore;
    for (const tenantId of tenantIds) {
      const tenant = yield* store.tenant(keyId, tenantId);
      if (!tenant?.purged || !tenant.stripe_customer_id) continue;
      yield* syncTenantBilling(tenant).pipe(Effect.catch((error) => Effect.logWarning("Could not cancel a purged tenant's Stripe subscription", error)));
    }
  });

export const resyncBilling = Effect.gen(function* () {
  const store = yield* TenantStore;
  for (const tenant of yield* store.billedTenants()) {
    yield* syncTenantBilling(tenant).pipe(Effect.catch((error) => Effect.logWarning("Could not resync a tenant's Stripe subscription", error)));
  }
});

export const meterDate = (now: number) => new Date(now * 1000).toISOString().slice(0, 10);

export const reportUsage = Effect.gen(function* () {
  const store = yield* TenantStore;
  const connections = yield* Connections;
  const now = yield* nowSeconds;
  for (const server of yield* store.connectedServers()) {
    if (!(yield* isHosted(server.key_id))) continue;
    const usage = yield* connections.request(server.key_id, { type: "usage", body: {} }).pipe(
      Effect.catchTag("ServerRequestFailed", (error) => Effect.logWarning("Could not read a hosted server's usage", error.error).pipe(Effect.as(null))),
    );
    for (const entry of usage?.tenants ?? []) {
      const tenant = yield* store.tenant(server.key_id, entry.tenant_id);
      const customer = tenant?.stripe_customer_id;
      if (!tenant || !customer || !isLive(tenant.subscription_status)) continue;
      yield* StripeClient.call((client) =>
        client.billing.meterEvents.create({
          event_name: METER_EVENT_NAME,
          identifier: `${customer}:${meterDate(now)}`,
          payload: { stripe_customer_id: customer, value: String(billableDevices(entry.active_devices)) },
        }),
      ).pipe(Effect.catch((error) => Effect.logWarning("Could not report hosted device usage", error)));
    }
  }
});