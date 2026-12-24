import { Effect } from "effect";
import { billableDevices, currentSubscription, isHosted, isLive, METER_EVENT_NAME, pushLimit, referenceIdFor, syncSubscriptionsFromStripe } from "./billing";
import { checkVendorKeyActivity } from "./alerts";
import { Connections } from "./connections";
import { nowSeconds } from "./common";
import { StripeClient } from "./stripe";
import { VendorStore } from "./store";
import { TenantStore } from "./tenant-store";
import { renewVendorCertificate } from "./vendor";

const meterDate = (now: number) => new Date(now * 1000).toISOString().slice(0, 10);

const resyncSubscriptions = Effect.gen(function* () {
  const store = yield* TenantStore;
  for (const referenceId of yield* store.subscriptionReferences()) {
    yield* syncSubscriptionsFromStripe(referenceId).pipe(Effect.catch((error) => Effect.logWarning("Could not resync Stripe subscriptions", error)));
  }
});

const hostedConnected = Effect.gen(function* () {
  const store = yield* TenantStore;
  const servers = [];
  for (const server of yield* store.connectedServers()) {
    if (yield* isHosted(server.key_id)) servers.push(server);
  }
  return servers;
});

const pushLimits = Effect.gen(function* () {
  const store = yield* TenantStore;
  for (const server of yield* hostedConnected) {
    for (const tenant of yield* store.tenantsOf(server.key_id)) {
      if (!tenant.deleted) yield* pushLimit(server.key_id, tenant.tenant_id);
    }
  }
});

const reportUsage = (now: number) =>
  Effect.gen(function* () {
    const store = yield* TenantStore;
    const connections = yield* Connections;
    const billable = new Map<string, number>();
    for (const server of yield* hostedConnected) {
      const usage = yield* connections.request(server.key_id, { type: "usage", body: {} }).pipe(
        Effect.catchTag("ServerRequestFailed", (error) => Effect.logWarning("Could not read a hosted server's usage", error.error).pipe(Effect.as(null))),
      );
      for (const tenant of usage?.tenants ?? []) {
        const subscription = currentSubscription(yield* store.subscriptionsFor(referenceIdFor(server.key_id, tenant.tenant_id)));
        if (!subscription || !isLive(subscription.status) || !subscription.stripe_customer_id) continue;
        const customer = subscription.stripe_customer_id;
        billable.set(customer, (billable.get(customer) ?? 0) + billableDevices(tenant.active_devices));
      }
    }
    for (const [customer, value] of billable) {
      yield* StripeClient.call((stripe) =>
        stripe.billing.meterEvents.create({
          event_name: METER_EVENT_NAME,
          identifier: `${customer}:${meterDate(now)}`,
          payload: { stripe_customer_id: customer, value: String(value) },
        }),
      ).pipe(Effect.catch((error) => Effect.logWarning("Could not report hosted device usage", error)));
    }
  });

export const dailyCron = Effect.fn("cron.daily")(function* () {
  const now = yield* nowSeconds;
  yield* renewVendorCertificate().pipe(Effect.catch((error) => Effect.logError("Vendor certificate renewal failed", error)));
  yield* checkVendorKeyActivity().pipe(Effect.catch((error) => Effect.logError("Vendor key check failed", error)));
  yield* resyncSubscriptions;
  yield* pushLimits;
  yield* reportUsage(now);
  const vendor = yield* VendorStore;
  yield* vendor.tokensDeleteExpired(now);
});
