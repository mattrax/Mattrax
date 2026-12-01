import { Schema } from "effect";

export const BillingPortalRequest = Schema.Struct({ returnUrl: Schema.String });

export const BillingPortalResponse = Schema.Struct({ url: Schema.String });

/** A Checkout Session redirect that buys the per-device plan. */
export const BillingCheckoutRequest = Schema.Struct({
  /**
   * Free-trial length in days. Stripe caps trials at 730 days; omitting the
   * field starts the subscription without a trial.
   */
  trialDays: Schema.optional(Schema.Int.check(Schema.isBetween({ minimum: 1, maximum: 730 }))),
});

export type BillingCheckoutRequest = typeof BillingCheckoutRequest.Type;

export const BillingCheckoutResponse = Schema.Struct({
  /** Stripe-hosted Checkout URL the browser is redirected to. */
  url: Schema.String,
});

export const BillingInvoiceStatus = Schema.Literals([
  "draft",
  "open",
  "paid",
  "uncollectible",
  "void",
]);

/** One Stripe invoice, restated without internal Stripe identifiers. */
export const BillingInvoice = Schema.Struct({
  id: Schema.String,
  number: Schema.NullOr(Schema.String),
  status: Schema.NullOr(BillingInvoiceStatus),
  /** Minor units in the invoice currency (for example cents). */
  total: Schema.Number,
  amountDue: Schema.Number,
  amountPaid: Schema.Number,
  currency: Schema.String,
  createdAt: Schema.String,
  periodStart: Schema.NullOr(Schema.String),
  periodEnd: Schema.NullOr(Schema.String),
  hostedInvoiceUrl: Schema.NullOr(Schema.String),
  pdfUrl: Schema.NullOr(Schema.String),
});

export type BillingInvoice = typeof BillingInvoice.Type;

export const BillingInvoicesResponse = Schema.Struct({
  invoices: Schema.Array(BillingInvoice),
});

export type BillingInvoicesResponse = typeof BillingInvoicesResponse.Type;

/**
 * The organisation projection billing keys a Stripe customer by.
 *
 * The application supplies it on every hosted call; the services deployment
 * stores it on its tenant row.
 */
export const BillingOrganization = Schema.Struct({
  id: Schema.String,
  name: Schema.String,
});

export type BillingOrganization = typeof BillingOrganization.Type;

/**
 * Usage the application reports so billing can reconcile paid seats.
 *
 * This is both the sender's value and the receiver's wire body: it used to be a
 * plain type on the application side and a separate Schema on the services
 * side, which let the two disagree about which fields were required.
 */
export const BillingUsage = Schema.Struct({
  organizationId: Schema.optional(Schema.NullOr(Schema.String)),
  /** Enrolled devices; the number of paid seats. */
  deviceCount: Schema.Number,
  /** Devices in every state, used for limit messaging. Defaults to deviceCount. */
  devicesUsed: Schema.optional(Schema.Number),
  /** Tenants owned by the account, used for tenant-limit messaging. */
  tenantCount: Schema.Number,
});

export type BillingUsage = typeof BillingUsage.Type;

/**
 * The entitlement the services deployment pushes to the application.
 *
 * The application caches the plan and status so limit checks stay local.
 * `revision` is monotonic: a receiver applies only a strictly newer snapshot,
 * so both ends agree that revision 0 is never a valid wire value.
 */
export const BillingEntitlement = Schema.Struct({
  organizationId: Schema.String,
  plan: Schema.String,
  status: Schema.optional(Schema.NullOr(Schema.String)),
  /** Monotonic revision of the billing transaction that produced this snapshot. */
  revision: Schema.Int.check(Schema.isGreaterThanOrEqualTo(1)),
});

export type BillingEntitlement = typeof BillingEntitlement.Type;

/*
 * Hosted-tenant billing bodies, sent from the application deployment to the
 * services deployment. The route handlers decode these and the sender builds
 * them, so a field rename is one edit.
 */

export const HostedBillingSummaryRequest = Schema.Struct({
  organizationId: Schema.String,
  accountId: Schema.String,
  organization: BillingOrganization,
  usage: BillingUsage,
});

export type HostedBillingSummaryRequest = typeof HostedBillingSummaryRequest.Type;

export const HostedBillingPortalRequest = Schema.Struct({
  origin: Schema.String,
  tenantId: Schema.String,
  organization: BillingOrganization,
  returnUrl: Schema.optional(Schema.NullOr(Schema.String)),
});

export type HostedBillingPortalRequest = typeof HostedBillingPortalRequest.Type;

export const HostedBillingCheckoutRequest = Schema.Struct({
  origin: Schema.String,
  tenantId: Schema.String,
  organization: BillingOrganization,
  usage: BillingUsage,
  request: Schema.optional(
    Schema.NullOr(
      Schema.Struct({ trialDays: Schema.optional(Schema.NullOr(Schema.Number)) }),
    ),
  ),
});

export type HostedBillingCheckoutRequest = typeof HostedBillingCheckoutRequest.Type;

export const HostedBillingInvoicesRequest = Schema.Struct({
  organization: BillingOrganization,
});

export type HostedBillingInvoicesRequest = typeof HostedBillingInvoicesRequest.Type;

/** A usage report must name the tenant it belongs to. */
export const HostedBillingUsageRequest = Schema.Struct({
  ...BillingUsage.fields,
  organizationId: Schema.String,
});

export type HostedBillingUsageRequest = typeof HostedBillingUsageRequest.Type;

export const HostedBillingRenameRequest = Schema.Struct({
  tenantId: Schema.String,
  name: Schema.String,
});

export type HostedBillingRenameRequest = typeof HostedBillingRenameRequest.Type;

export const HostedBillingTeardownRequest = Schema.Struct({ tenantId: Schema.String });

export type HostedBillingTeardownRequest = typeof HostedBillingTeardownRequest.Type;

/**
 * Delivery history filters. `event` is a webhook event name (or
 * `webhook.test`); `status` narrows to succeeded/failed. The list is always
 * scoped to the endpoint and the 30-day retention window.
 */
