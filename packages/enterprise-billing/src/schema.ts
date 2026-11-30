import { index, integer, sqliteTable, text, uniqueIndex } from "drizzle-orm/sqlite-core";

/**
 * Schema for the hosted services deployment (`services.mattrax.app`).
 *
 * The services database is Cloudflare D1 (SQLite). These tables are
 * deliberately separate from the main application schema and live in their own
 * database. The `services_` prefix makes the boundary visible in SQL.
 *
 * Billing rows reference tenants by id only. There is no foreign key into the
 * application database: the services deployment must keep working when the
 * application database is unavailable, unavailable to us, or self-hosted by a
 * customer.
 *
 * SQLite storage decisions:
 * - timestamps are Unix milliseconds (`timestamp_ms`) so a Date round-trips;
 * - booleans are `0`/`1` integers exposed as booleans;
 * - the entitlement revision is a 32-bit-safe integer (it only ever counts
 *   billing mutations for one subscription).
 */

const id = (name = "id") => text(name);

const shortText = (name: string) => text(name);

const timestamp = (name: string) => integer(name, { mode: "timestamp_ms" });

/**
 * A self-hosted deployment licensed to run Mattrax.
 *
 * Hosted tenants are billed through `subscription`; a self-hosted operator is
 * billed once for the whole deployment. The licence key is stored hashed and
 * authenticates the deployment's calls to the services API.
 */
export const deploymentLicense = sqliteTable(
  "services_deployment_license",
  {
    id: id().primaryKey(),
    name: shortText("name").notNull(),
    licenseKeyHash: shortText("license_key_hash").notNull(),
    licenseKeyPrefix: shortText("license_key_prefix").notNull(),
    /** Public origin of the deployment, bound on first contact. */
    origin: shortText("origin"),
    contactEmail: shortText("contact_email"),
    stripeCustomerId: shortText("stripe_customer_id"),
    stripeSubscriptionId: shortText("stripe_subscription_id"),
    plan: shortText("plan").notNull().default("device"),
    status: shortText("status"),
    deviceCount: integer("device_count").notNull().default(0),
    tenantCount: integer("tenant_count").notNull().default(0),
    periodEnd: timestamp("period_end"),
    cancelAtPeriodEnd: integer("cancel_at_period_end", { mode: "boolean" })
      .notNull()
      .default(false),
    lastSeenAt: timestamp("last_seen_at"),
    createdAt: timestamp("created_at").notNull(),
    updatedAt: timestamp("updated_at").notNull(),
  },
  (table) => [
    uniqueIndex("services_deployment_license_key_unique").on(table.licenseKeyHash),
    uniqueIndex("services_deployment_license_customer_unique").on(table.stripeCustomerId),
  ],
);

/**
 * Billing projection of a hosted tenant.
 *
 * Cloud owns tenant identity; this row only stores what Stripe needs. It is
 * created lazily the first time a tenant asks to manage billing, so an
 * unbilled tenant costs nothing.
 */
export const tenant = sqliteTable(
  "services_tenant",
  {
    id: id().primaryKey(),
    name: shortText("name").notNull(),
    stripeCustomerId: shortText("stripe_customer_id"),
    /** Last time the entitlement was pushed to the application deployment. */
    entitlementSyncedAt: timestamp("entitlement_synced_at"),
    createdAt: timestamp("created_at").notNull(),
    updatedAt: timestamp("updated_at").notNull(),
  },
  (table) => [uniqueIndex("services_tenant_customer_unique").on(table.stripeCustomerId)],
);

/** The Stripe subscription that grants a hosted tenant its plan. */
export const subscription = sqliteTable(
  "services_subscription",
  {
    id: id().primaryKey(),
    plan: shortText("plan").notNull(),
    tenantId: shortText("tenant_id").notNull(),
    stripeCustomerId: shortText("stripe_customer_id"),
    stripeSubscriptionId: shortText("stripe_subscription_id"),
    status: shortText("status").notNull(),
    /**
     * Monotonic per-subscription entitlement version. Every billing mutation
     * increments it in the same transaction as the plan/status change; the
     * application only accepts a push whose revision is newer.
     */
    entitlementRevision: integer("entitlement_revision", { mode: "number" }).notNull().default(0),
    periodStart: timestamp("period_start"),
    periodEnd: timestamp("period_end"),
    cancelAtPeriodEnd: integer("cancel_at_period_end", { mode: "boolean" }),
    createdAt: timestamp("created_at").notNull(),
    updatedAt: timestamp("updated_at").notNull(),
  },
  (table) => [
    uniqueIndex("services_subscription_tenant_unique").on(table.tenantId),
    uniqueIndex("services_subscription_stripe_unique").on(table.stripeSubscriptionId),
  ],
);

/**
 * Usage reported by the application deployment.
 *
 * Seat reconciliation needs the fleet size, but devices live in the
 * application database. The application reports a small snapshot so this
 * deployment never needs a second database connection.
 */
export const tenantUsage = sqliteTable("services_tenant_usage", {
  tenantId: id("tenant_id").primaryKey(),
  billableDevices: integer("billable_devices").notNull().default(0),
  devicesUsed: integer("devices_used").notNull().default(0),
  tenantCount: integer("tenant_count").notNull().default(0),
  reportedAt: timestamp("reported_at").notNull(),
});

/**
 * Stripe event ids already applied. The primary key is the dedupe key, so an
 * `ON CONFLICT DO NOTHING` insert claims the event exactly once, even when
 * two Worker requests process the same event concurrently.
 */
export const stripeEvent = sqliteTable(
  "services_stripe_event",
  {
    id: id().primaryKey(),
    type: shortText("type").notNull(),
    tenantId: shortText("tenant_id"),
    licenseId: shortText("license_id"),
    receivedAt: timestamp("received_at").notNull(),
  },
  (table) => [index("services_stripe_event_received_at_idx").on(table.receivedAt)],
);

/**
 * Manual approval for vendor-signed APNs CSRs on a self-hosted deployment.
 *
 * One row per deployment licence. Issuance is denied until an operator sets
 * `approved_at`; `revoked_at` turns it off again without discarding the audit
 * trail. The vendor never records the deployment's private key.
 */
export const apnsIdentityApproval = sqliteTable("services_apns_identity_approval", {
  licenseId: id("license_id").primaryKey(),
  approvedAt: timestamp("approved_at"),
  approvedBy: shortText("approved_by").notNull(),
  note: text("note"),
  revokedAt: timestamp("revoked_at"),
  revokedBy: shortText("revoked_by"),
  revokedNote: text("revoked_note"),
  createdAt: timestamp("created_at").notNull(),
  updatedAt: timestamp("updated_at").notNull(),
});

/**
 * One vendor signature per CSR. `id` is derived from the CSR hash, so a retry
 * returns the original plist instead of creating another signing record.
 * The stored CSR and plist are public material: the deployment keeps the only
 * private key.
 */
export const apnsIdentityRequest = sqliteTable(
  "services_apns_identity_request",
  {
    id: id().primaryKey(),
    licenseId: shortText("license_id").notNull(),
    csrSha256: shortText("csr_sha256").notNull(),
    organization: shortText("organization").notNull(),
    organizationalUnit: shortText("organizational_unit").notNull(),
    plist: text("plist").notNull(),
    certificateSigningRequest: text("certificate_signing_request").notNull(),
    signature: text("signature").notNull(),
    certificateChain: text("certificate_chain").notNull(),
    /** Thumbprint of the vendor certificate that produced this signature. */
    vendorCertificateSha256: shortText("vendor_certificate_sha256"),
    vendorCertificateNotAfter: timestamp("vendor_certificate_not_after"),
    createdAt: timestamp("created_at").notNull(),
    updatedAt: timestamp("updated_at"),
  },
  (table) => [
    uniqueIndex("services_apns_identity_request_csr_unique").on(table.licenseId, table.csrSha256),
    index("services_apns_identity_request_license_idx").on(table.licenseId, table.createdAt),
  ],
);

/**
 * Fixed-window counters for the signing route. D1 is the only shared store the
 * Worker has, so the counter lives next to the licence rather than in isolate
 * memory (which would let a caller multiply its quota by the isolate count).
 */
export const apnsIdentityRateLimit = sqliteTable("services_apns_identity_rate_limit", {
  key: id("key").primaryKey(),
  windowStart: timestamp("window_start").notNull(),
  count: integer("count").notNull(),
  updatedAt: timestamp("updated_at").notNull(),
});

/**
 * A public deployment key registered by a self-hosted installation.
 *
 * The private key never reaches services. One licence may have several rows
 * during a rotation: the new key is registered first, both are accepted while
 * the operator finishes the rollout, and the old one is explicitly revoked
 * afterwards. `id` is the public fingerprint, so registration is naturally
 * idempotent.
 */
export const deploymentIdentity = sqliteTable(
  "services_deployment_identity",
  {
    /** `sha256:<64 hex>` fingerprint of the public key. */
    id: id().primaryKey(),
    licenseId: shortText("license_id").notNull(),
    /** base64url raw Ed25519 public key. Public material only. */
    publicKey: text("public_key").notNull(),
    fingerprint: shortText("fingerprint").notNull(),
    algorithm: shortText("algorithm").notNull().default("Ed25519"),
    createdAt: timestamp("created_at").notNull(),
    updatedAt: timestamp("updated_at").notNull(),
    /** Set when a newer key replaced this one; the key stays usable. */
    rotatedAt: timestamp("rotated_at"),
    /** A revoked key is no longer accepted for signatures. */
    revokedAt: timestamp("revoked_at"),
    lastSeenAt: timestamp("last_seen_at"),
  },
  (table) => [
    uniqueIndex("services_deployment_identity_license_fingerprint_unique").on(
      table.licenseId,
      table.fingerprint,
    ),
    index("services_deployment_identity_license_idx").on(table.licenseId, table.createdAt),
    index("services_deployment_identity_revoked_idx").on(table.revokedAt),
  ],
);

export const servicesSchema = {
  deploymentIdentity,
  deploymentLicense,
  tenant,
  subscription,
  tenantUsage,
  stripeEvent,
  apnsIdentityApproval,
  apnsIdentityRequest,
  apnsIdentityRateLimit,
} as const;
