import { Effect } from "effect";
import { DAY, nowSeconds } from "./common";
import {
  BILLABLE_HEARTBEAT_WINDOW,
  FREE_DEVICES_PER_SERVER,
  LIVE_SUBSCRIPTION_STATUSES,
  METER_EVENT_NAME,
  setLinkStatus,
  syncSelfHostedItem,
  syncSubscriptionsFromStripe,
} from "./billing";
import { LinkStore } from "./link-store";
import { sendApnsExpiryEmail, sendDeviceLimitEmail } from "./email";
import { ServicesConfig } from "./platform";
import { StripeClient } from "./stripe";
import { VendorStore } from "./store";
import { renewVendorCertificate } from "./vendor";
import { checkVendorKeyActivity } from "./alerts";

export const SELF_HOSTED_HEARTBEAT_GRACE = 72 * 60 * 60;
export const DEVICE_LIMIT_NOTICE_EVENT = "device_limit_email";
export const APNS_NOTICE_DAYS = [30, 7] as const;
/** Notices are remembered per expiry date, so a certificate that comes back with the same expiry is not noticed again. */
const APNS_NOTICES_KEPT = 16;
export const AUDIT_RETENTION = 730 * DAY;

const meterDate = (now: number) => new Date(now * 1000).toISOString().slice(0, 10);

const reportMeters = (now: number) =>
  Effect.gen(function* () {
    const links = yield* LinkStore;
    const rows = yield* links.hostedBillableByOrganization(now - BILLABLE_HEARTBEAT_WINDOW);
    for (const row of rows) {
      const subscriptions = (yield* links.subscriptionsFor(row.organization_id)).filter(
        (subscription) => LIVE_SUBSCRIPTION_STATUSES.includes(subscription.status) && subscription.stripe_customer_id,
      );
      const customer = subscriptions[0]?.stripe_customer_id;
      if (!customer) continue;
      yield* StripeClient.call((stripe) =>
        stripe.billing.meterEvents.create({
          event_name: METER_EVENT_NAME,
          identifier: `${row.organization_id}:${meterDate(now)}`,
          payload: { stripe_customer_id: customer, value: String(row.billable) },
        }),
      ).pipe(Effect.catch((error) => Effect.logWarning("Could not report hosted device usage", error)));
    }
  });

const deviceLimitNotices = (now: number) =>
  Effect.gen(function* () {
    const config = yield* ServicesConfig;
    const links = yield* LinkStore;
    const rows = yield* links.hostedBillableByOrganization(now - BILLABLE_HEARTBEAT_WINDOW);
    const monthStart = Math.floor(Date.UTC(new Date(now * 1000).getUTCFullYear(), new Date(now * 1000).getUTCMonth(), 1) / 1000);
    for (const row of rows) {
      if (row.billable <= 0) continue;
      const live = (yield* links.subscriptionsFor(row.organization_id)).some((subscription) =>
        LIVE_SUBSCRIPTION_STATUSES.includes(subscription.status),
      );
      if (live) continue;
      const sent = yield* links.orgAuditCount(row.organization_id, DEVICE_LIMIT_NOTICE_EVENT, monthStart);
      if (sent > 0) continue;
      const recipients = yield* links.membersWithRoles(row.organization_id, ["owner", "admin"]);
      for (const recipient of recipients) {
        yield* sendDeviceLimitEmail(recipient.email, {
          organization: row.organization_id,
          billingUrl: `${config.publicUrl}/services/o/${row.organization_id}/billing`,
          devices: row.billable + FREE_DEVICES_PER_SERVER,
        }).pipe(Effect.catch((error) => Effect.logWarning("Could not send the device limit email", error)));
      }
      yield* links.audit({
        id: `ae_${row.organization_id}_${monthStart}`,
        at: now,
        actor: "system",
        event: DEVICE_LIMIT_NOTICE_EVENT,
        organizationId: row.organization_id,
      });
    }
  });

const apnsNotices = (now: number) =>
  Effect.gen(function* () {
    const config = yield* ServicesConfig;
    const links = yield* LinkStore;
    for (const link of yield* links.activeLinksWithApnsExpiry()) {
      const expires = link.apnsExpiresAt ?? 0;
      const sent = [...link.apnsNoticeSent];
      for (const days of APNS_NOTICE_DAYS) {
        const key = `${expires}:${days}d`;
        if (sent.includes(key) || expires - now > days * DAY) continue;
        const recipients = yield* links.membersWithRoles(link.organizationId, ["owner", "admin"]);
        for (const recipient of recipients) {
          yield* sendApnsExpiryEmail(recipient.email, {
            organization: link.organizationId,
            tenantName: link.tenantName,
            expiresOn: new Date(expires * 1000).toISOString().slice(0, 10),
            url: `${config.publicUrl}/services/o/${link.organizationId}/servers/${link.id}`,
          }).pipe(Effect.catch((error) => Effect.logWarning("Could not send the APNs expiry email", error)));
        }
        sent.push(key);
        yield* links.setApnsNoticeSent(link.id, sent.slice(-APNS_NOTICES_KEPT));
      }
    }
  });

const revokeStale = (now: number) =>
  Effect.gen(function* () {
    const links = yield* LinkStore;
    for (const link of yield* links.staleSelfHosted(now - SELF_HOSTED_HEARTBEAT_GRACE)) {
      yield* setLinkStatus(link, "revoked");
    }
  });

const resyncSubscriptions = () =>
  Effect.gen(function* () {
    const links = yield* LinkStore;
    const organizations = new Set((yield* links.subscriptionCustomers()).map((customer) => customer.reference_id));
    for (const organizationId of organizations) {
      yield* syncSubscriptionsFromStripe(organizationId).pipe(
        Effect.catch((error) => Effect.logWarning("Could not resync Stripe subscriptions", error)),
      );
    }
  });

const resync = () =>
  Effect.gen(function* () {
    const links = yield* LinkStore;
    for (const organizationId of yield* links.organizationsToBill()) {
      yield* syncSelfHostedItem(organizationId).pipe(
        Effect.catch((error) => Effect.logWarning("Could not resync the self-hosted item", error)),
      );
    }
  });

const cleanup = (now: number) =>
  Effect.gen(function* () {
    const links = yield* LinkStore;
    const vendor = yield* VendorStore;
    yield* links.deleteExpiredApprovals(now);
    yield* vendor.tokensDeleteExpired(now);
    yield* links.deleteAuditBefore(now - AUDIT_RETENTION);
  });

export const dailyCron = Effect.fn("cron.daily")(function* () {
  const now = yield* nowSeconds;
  yield* renewVendorCertificate().pipe(Effect.catch((error) => Effect.logError("Vendor certificate renewal failed", error)));
  yield* checkVendorKeyActivity().pipe(Effect.catch((error) => Effect.logError("Vendor key check failed", error)));
  yield* resyncSubscriptions();
  yield* resync();
  yield* reportMeters(now);
  yield* deviceLimitNotices(now);
  yield* apnsNotices(now);
  yield* revokeStale(now);
  yield* cleanup(now);
});
