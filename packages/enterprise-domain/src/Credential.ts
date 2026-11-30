import { Schema } from "effect";
import { EmailAddress } from "./Email.js";
import { NullableString } from "./Errors.js";
import { CredentialLevel } from "./Device.js";

export const ApnsInfo = Schema.Struct({
  configured: Schema.Boolean,
  email: Schema.optional(NullableString),
  topic: Schema.optional(NullableString),
  commonName: Schema.optional(NullableString),
  expiresAt: Schema.optional(NullableString),
  /** Whole days until expiry; zero or negative once expired. */
  daysLeft: Schema.optional(Schema.NullOr(Schema.Number)),
  level: Schema.optional(CredentialLevel),
  /** Whether a private key is stored alongside the certificate. */
  keyConfigured: Schema.optional(Schema.Boolean),
  /** null when there is no stored key to compare against the certificate. */
  keyMatchesCertificate: Schema.optional(Schema.NullOr(Schema.Boolean)),
  /** null when the certificate cannot be parsed. */
  topicMatchesCertificate: Schema.optional(Schema.NullOr(Schema.Boolean)),
  /** Apple Push Certificates Portal: renew here with the same Apple Account. */
  renewalUrl: Schema.optional(Schema.String),
});

export type ApnsInfo = typeof ApnsInfo.Type;

/**
 * Vendor-signed APNs identity states for a self-hosted deployment.
 *
 * The vendor never sees the tenant's private key: the deployment generates the
 * key and CSR locally, and the services deployment signs the public CSR after
 * the licence subscription is active and an operator has approved the request.
 */
export const ApnsIdentityState = Schema.Literals([
  "not_configured",
  "not_subscribed",
  "pending_approval",
  "approved",
  "revoked",
  "expired",
  "error",
]);

export type ApnsIdentityState = typeof ApnsIdentityState.Type;

/** Tenant-visible approval state only; operator identity/notes stay internal. */
export const ApnsIdentityApproval = Schema.Struct({
  approvedAt: NullableString,
  revokedAt: NullableString,
});

export type ApnsIdentityApproval = typeof ApnsIdentityApproval.Type;

export const ApnsIdentityStatus = Schema.Struct({
  /** Whether this deployment can ask the vendor to sign a CSR at all. */
  available: Schema.Boolean,
  state: ApnsIdentityState,
  message: Schema.String,
  subscription: Schema.optional(
    Schema.Struct({
      plan: NullableString,
      status: NullableString,
      active: Schema.Boolean,
      periodEnd: NullableString,
    }),
  ),
  approval: Schema.optional(Schema.NullOr(ApnsIdentityApproval)),
  vendorCertificateNotAfter: Schema.optional(NullableString),
  requestId: Schema.optional(NullableString),
});

export type ApnsIdentityStatus = typeof ApnsIdentityStatus.Type;

export const ApnsCsrResponse = Schema.Struct({
  plist: Schema.String,
  /** Stable id of the vendor signature record, when signing went through services. */
  requestId: Schema.optional(NullableString),
});

export type ApnsCsrResponse = typeof ApnsCsrResponse.Type;

export const UploadApnsRequest = Schema.Struct({ email: EmailAddress, cert: Schema.String });
