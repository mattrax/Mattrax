import { Effect } from "effect";
import type Stripe from "stripe";
import { nowSeconds } from "./common";
import { FREE_DEVICES_PER_TENANT } from "./constants";
import { Connections } from "./connections";
import type { MattraxAccount } from "./matching";
import { ServicesConfig } from "./platform";
import type { TenantLimit } from "./protocol";
import type { AppServices } from "./runtime";
import { isKeyId } from "./signing";
import { PRICE_LOOKUP_KEYS, StripeClient } from "./stripe";
import type { StripePriceIds } from "./stripe";
import { TenantStore } from "./tenant-store";
import type { SubscriptionRow } from "./tenant-store";
import { parseTenantId } from "./tokens";

export const PLAN_CLOUD = "services";
export const METER_EVENT_NAME = "mattrax_cloud_active_devices";
export const LIVE_SUBSCRIPTION_STATUSES = ["active", "trialing", "past_due"];
export const BILLING_PERMISSION = "billing:manage";
export const UNREACHABLE_MESSAGE = "Mattrax Cloud Services couldn't reach your server, try again.";

export type BillingAction = "upgrade-subscription" | "list-subscription" | "cancel-subscription" | "restore-subscription" | "billing-portal";

export const BILLING_ACTION_NAMES: Record<BillingAction, string> = {
  "upgrade-subscription": "billing.checkout",
  "list-subscription": "billing.list",
  "cancel-subscription": "billing.cancel",
  "restore-subscription": "billing.restore",
  "billing-portal": "billing.portal",
};

export const stripePlans = (prices: StripePriceIds) => [
  { name: PLAN_CLOUD, priceId: prices.cloudDevice, lookupKey: PRICE_LOOKUP_KEYS.cloudDevice, freeTrial: { days: 30 } },
];

export interface TenantReference {
  readonly keyId: string;
  readonly tenantId: string;
}

export const referenceIdFor = (keyId: string, tenantId: string) => `${keyId}/${tenantId}`;

export function parseReferenceId(referenceId: string): TenantReference | null {
  const parts = referenceId.split("/");
  if (parts.length !== 2) return null;
  const [keyId, tenant] = parts;
  const tenantId = tenant === undefined ? null : parseTenantId(tenant);
  if (keyId === undefined || !isKeyId(keyId) || tenantId !== tenant || tenantId === null) return null;
  return { keyId, tenantId };
}

export const isLive = (status: string) => LIVE_SUBSCRIPTION_STATUSES.includes(status);

export const enrollmentLimit = (hosted: boolean, subscribed: boolean): number | null => (hosted && !subscribed ? FREE_DEVICES_PER_TENANT : null);

export const billableDevices = (activeDevices: number) => Math.max(0, activeDevices - FREE_DEVICES_PER_TENANT);

export const isHosted = (keyId: string) => Effect.map(ServicesConfig, (config) => config.hostedServerKeys.includes(keyId));

export const hasLiveSubscription = (referenceId: string) =>
  Effect.gen(function* () {
    const store = yield* TenantStore;
    return (yield* store.subscriptionsFor(referenceId)).some((subscription) => isLive(subscription.status));
  });

export const currentSubscription = (rows: readonly SubscriptionRow[]) => rows.findLast((row) => isLive(row.status)) ?? rows.at(-1) ?? null;

export const syncSubscriptionsFromStripe = (referenceId: string) =>
  Effect.gen(function* () {
    const store = yield* TenantStore;
    const rows = (yield* store.subscriptionsFor(referenceId)).map((row) => ({ ...row }));
    const customers = [...new Set(rows.map((row) => row.stripe_customer_id).filter((id): id is string => id !== null))];
    const listed: Stripe.Subscription[] = [];
    for (const customer of customers) {
      const page = yield* StripeClient.call((stripe) => stripe.subscriptions.list({ customer, status: "all", limit: 100 }));
      listed.push(...page.data);
    }
    listed.sort((a, b) => a.created - b.created || a.id.localeCompare(b.id));
    const live = (subscription: Stripe.Subscription) => isLive(subscription.status);
    const changed = new Set<string>();

    for (const subscription of listed) {
      const tracked = rows.find((row) => row.stripe_subscription_id === subscription.id);
      if (tracked) {
        if (tracked.status !== subscription.status) {
          yield* store.setSubscriptionState(tracked.id, subscription.id, subscription.status);
          tracked.status = subscription.status;
          changed.add(tracked.id);
        }
        continue;
      }
      const owner = rows.find((row) => row.id === subscription.metadata?.subscriptionId);
      if (!owner || subscription.metadata?.referenceId !== referenceId) continue;
      const current = listed.find((candidate) => candidate.id === owner.stripe_subscription_id);
      if (current && (live(current) || !live(subscription))) continue;
      yield* store.setSubscriptionState(owner.id, subscription.id, subscription.status);
      owner.stripe_subscription_id = subscription.id;
      owner.status = subscription.status;
      changed.add(owner.id);
    }

    const ours = listed.filter(
      (subscription) =>
        live(subscription) &&
        (rows.some((row) => row.stripe_subscription_id === subscription.id) || subscription.metadata?.referenceId === referenceId),
    );
    const kept = ours.find((subscription) => rows.some((row) => row.stripe_subscription_id === subscription.id)) ?? ours[0];
    for (const duplicate of ours) {
      if (duplicate === kept) continue;
      const cancelled = yield* StripeClient.call((stripe) => stripe.subscriptions.cancel(duplicate.id));
      yield* Effect.logWarning("Cancelled a duplicate Stripe subscription", { referenceId, subscription: duplicate.id });
      const row = rows.find((candidate) => candidate.stripe_subscription_id === duplicate.id);
      if (row) {
        yield* store.setSubscriptionState(row.id, duplicate.id, cancelled.status);
        changed.add(row.id);
      }
    }
    if (changed.size > 0) yield* pushLimitFor(referenceId);
    return changed.size > 0;
  });

export const hasLiveSubscriptionNow = (referenceId: string) =>
  Effect.gen(function* () {
    if (yield* hasLiveSubscription(referenceId)) return true;
    yield* syncSubscriptionsFromStripe(referenceId);
    return yield* hasLiveSubscription(referenceId);
  });

export const tenantLimit = (keyId: string, tenantId: string) =>
  Effect.gen(function* () {
    const hosted = yield* isHosted(keyId);
    return enrollmentLimit(hosted, yield* hasLiveSubscription(referenceIdFor(keyId, tenantId)));
  });

export const hostedLimits = (keyId: string) =>
  Effect.gen(function* () {
    if (!(yield* isHosted(keyId))) return [];
    const store = yield* TenantStore;
    const limits: TenantLimit[] = [];
    for (const tenant of yield* store.tenantsOf(keyId)) {
      if (tenant.deleted) continue;
      limits.push({ tenant_id: tenant.tenant_id, limit: yield* tenantLimit(keyId, tenant.tenant_id) });
    }
    return limits;
  });

export const pushLimit = (keyId: string, tenantId: string) =>
  Effect.gen(function* () {
    if (!(yield* isHosted(keyId))) return;
    const connections = yield* Connections;
    const limit = yield* tenantLimit(keyId, tenantId);
    yield* connections.request(keyId, { type: "set_limit", body: { tenant_id: tenantId, limit } });
  }).pipe(Effect.catchTag("ServerRequestFailed", (error) => Effect.logInfo("Could not send set_limit", { keyId, tenantId, error: error.error })));

export const pushLimitFor = (referenceId: string) =>
  Effect.gen(function* () {
    const reference = parseReferenceId(referenceId);
    if (reference) yield* pushLimit(reference.keyId, reference.tenantId);
  }) satisfies Effect.Effect<void, never, AppServices>;

export type BillingDecision = "allowed" | "refused" | "unreachable";

export const authorizeBilling = (input: {
  readonly account: MattraxAccount;
  readonly referenceId: string;
  readonly action: BillingAction;
  readonly idToken: (audience: string, now: number) => Promise<string>;
}) =>
  Effect.gen(function* () {
    const reference = parseReferenceId(input.referenceId);
    if (!reference || !(yield* isHosted(reference.keyId))) return "refused";
    const store = yield* TenantStore;
    const connections = yield* Connections;
    if (!(yield* store.tenant(reference.keyId, reference.tenantId))) return "refused";
    const server = yield* store.server(reference.keyId);
    const fallback = Effect.map(store.permissionsOn(input.account, reference.keyId, reference.tenantId), (permissions) =>
      permissions.includes(BILLING_PERMISSION),
    );
    let allowed: boolean;
    if (!server?.origin) {
      allowed = yield* fallback;
    } else {
      const origin = server.origin;
      const now = yield* nowSeconds;
      const idToken = yield* Effect.tryPromise(() => input.idToken(origin, now)).pipe(Effect.orDie);
      const answer = yield* connections
        .request(reference.keyId, {
          type: "authorize",
          body: { id_token: idToken, tenant_id: reference.tenantId, permission: BILLING_PERMISSION, action: BILLING_ACTION_NAMES[input.action] },
        })
        .pipe(
          Effect.map((reply): boolean | null => reply.allowed),
          Effect.catchTag("ServerRequestFailed", (error) => (error.notConnected ? fallback : Effect.succeed(null))),
        );
      if (answer === null) return "unreachable";
      allowed = answer;
    }
    if (!allowed) return "refused" as BillingDecision;
    if (input.action !== "upgrade-subscription") return "allowed";
    const subscribed = yield* hasLiveSubscriptionNow(input.referenceId).pipe(
      Effect.catch((error) => Effect.logWarning("Could not check the tenant's subscription", error).pipe(Effect.as(true))),
    );
    return subscribed ? "refused" : "allowed";
  });
