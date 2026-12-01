import { Effect, Layer, Option, Schema } from "effect";
import { HttpRouter, HttpServerResponse } from "effect/http";
import type { HttpServerRequest } from "effect/http";
import { ApnsIdentityStatus } from "@mattrax/enterprise-domain";
import {
  buildApnsCsrPlist,
  inspectApnsCsr,
  validateApnsVendorIdentity,
} from "@mattrax/apns/csr";
import {
  bindDeploymentLicenseOrigin,
  authenticateDeploymentLicense,
  consumeApnsIdentityRateLimit,
  loadApnsIdentityApproval,
  loadApnsIdentityRequest,
  saveApnsIdentityRequest,
  ServicesDbService,
} from "@mattrax/enterprise-billing";
import type {
  ApnsIdentityApprovalRow,
  ApnsIdentityRequestRow,
  ServicesDb,
} from "@mattrax/enterprise-billing";

/**
 * Vendor-signed APNs identities for self-hosted deployments.
 *
 * The deployment generates the RSA key pair and CSR locally and keeps the
 * private key. This route only signs the public CSR after the deployment
 * licence has an active subscription and an operator approval record. It never
 * stores or returns a tenant private key or the vendor signing key.
 */

export type ApnsIdentityConfig = {
  /** Apple MDM vendor certificate, PEM. */
  readonly vendorCertificatePem?: string;
  /** Apple MDM vendor private key, PEM. Never leaves this process. */
  readonly vendorPrivateKeyPem?: string;
  /** Signing requests allowed per licence in one window. */
  readonly rateLimit?: number;
  /** Fixed window length; defaults to one minute. */
  readonly rateLimitWindowSeconds?: number;
  /** Test seam. */
  readonly now?: () => Date;
  /** Test seam: accept a self-signed vendor fixture instead of Apple WWDR. */
  readonly allowSelfSignedVendor?: boolean;
};

const json = (body: Schema.Json, status = 200) =>
  HttpServerResponse.jsonUnsafe(body, {
    status,
    headers: { "cache-control": "no-store" },
  });

const problem = (message: string, status: number, state?: string) =>
  json(state ? { message, state } : { message }, status);

/** A CSR plist can be large, but nothing near a general API body. */
const MAX_IDENTITY_BODY_BYTES = 32 * 1_024;

const parseJson = (text: string): Schema.Json | undefined => {
  try {
    return Option.getOrUndefined(Schema.decodeUnknownOption(Schema.Json)(JSON.parse(text)));
  } catch {
    return undefined;
  }
};

const OriginBody = Schema.Struct({ origin: Schema.String });

const CsrBody = Schema.Struct({
  origin: Schema.String,
  csr: Schema.String,
  organization: Schema.optional(Schema.String),
  organizationalUnit: Schema.optional(Schema.String),
});

const bodyOf = <A>(
  request: HttpServerRequest.HttpServerRequest,
  codec: Schema.Decoder<A>,
): Effect.Effect<A | undefined> =>
  request.text.pipe(
    Effect.flatMap((text) =>
      text.length > MAX_IDENTITY_BODY_BYTES
        ? Effect.fail(new Error("The request body is too large."))
        : Effect.succeed(text),
    ),
    Effect.map((text) => Option.getOrUndefined(Schema.decodeUnknownOption(codec)(parseJson(text)))),
    Effect.catch(() => Effect.succeed(undefined)),
  );

const ACTIVE_SUBSCRIPTION_STATUSES = new Set(["active", "trialing"]);

const subscriptionActive = (
  license: { readonly status: string | null; readonly periodEnd: Date | null },
  now: Date,
) =>
  license.status !== null &&
  ACTIVE_SUBSCRIPTION_STATUSES.has(license.status) &&
  license.periodEnd !== null &&
  license.periodEnd.getTime() > now.getTime();

type DeploymentLicense = {
  readonly id: string;
  readonly plan: string;
  readonly status: string | null;
  readonly periodEnd: Date | null;
};

/**
 * The tenant-visible approval projection. Operator identity, internal notes
 * and revocation notes stay in the services database and are never returned.
 */
const approvalProjection = (row: ApnsIdentityApprovalRow | undefined) =>
  row
    ? {
        approvedAt: row.approvedAt?.toISOString() ?? null,
        revokedAt: row.revokedAt?.toISOString() ?? null,
      }
    : null;

const subscriptionProjection = (
  license: {
    readonly plan: string;
    readonly status: string | null;
    readonly periodEnd: Date | null;
  },
  now: Date,
) => ({
  plan: license.plan,
  status: license.status,
  active: subscriptionActive(license, now),
  periodEnd: license.periodEnd?.toISOString() ?? null,
});

/**
 * Read the current issuance state. The caller sees subscription and approval
 * detail so the UI can explain exactly which gate is closed.
 */
const identityStatus = (
  db: ServicesDb,
  license: DeploymentLicense,
  config: ApnsIdentityConfig,
  now: Date,
): Effect.Effect<ApnsIdentityStatus, unknown> =>
  Effect.gen(function* () {
    const approval = yield* loadApnsIdentityApproval(db, license.id);

    const subscription = subscriptionProjection(license, now);
    const approvalBody = approvalProjection(approval);

    const base = {
      subscription,
      approval: approvalBody,
    };

    const vendorCertificatePem = config.vendorCertificatePem;
    const vendorPrivateKeyPem = config.vendorPrivateKeyPem;

    if (!vendorCertificatePem || !vendorPrivateKeyPem)
      return {
        available: false,
        state: "not_configured",
        message:
          "Vendor APNs identity signing is not configured on the Mattrax services deployment.",
        ...base,
      };

    const validated = yield* Effect.option(
      Effect.tryPromise({
        try: () =>
          validateApnsVendorIdentity(
            {
              certificatePem: vendorCertificatePem,
              privateKeyPem: vendorPrivateKeyPem,
            },
            { allowSelfSigned: config.allowSelfSignedVendor },
          ),
        catch: () => new Error("The vendor signing identity is invalid."),
      }),
    );

    if (Option.isNone(validated))
      return {
        available: true,
        state: "error",
        message:
          "The Mattrax vendor signing identity is misconfigured. Contact Mattrax support.",
        ...base,
      };

    const vendorCertificateNotAfter = validated.value.notAfter.toISOString();

    if (now.getTime() < validated.value.notBefore.getTime() || now.getTime() >= validated.value.notAfter.getTime())
      return {
        available: true,
        state: "expired",
        message:
          "The Mattrax vendor signing certificate is not currently valid. Contact Mattrax support.",
        vendorCertificateNotAfter,
        ...base,
      };

    if (!subscription.active)
      return {
        available: true,
        state: "not_subscribed",
        message:
          "An active Mattrax subscription is required before a vendor-signed APNs CSR can be issued.",
        vendorCertificateNotAfter,
        ...base,
      };

    if (!approval?.approvedAt)
      return {
        available: true,
        state: "pending_approval",
        message:
          "Your subscription is active. APNs identity signing is awaiting manual approval by Mattrax.",
        vendorCertificateNotAfter,
        ...base,
      };

    if (approval.revokedAt)
      return {
        available: true,
        state: "revoked",
        message: "APNs identity signing approval was revoked. Contact Mattrax support.",
        vendorCertificateNotAfter,
        ...base,
      };

    return {
      available: true,
      state: "approved",
      message:
        "Vendor APNs identity signing is approved. Download the CSR and upload it to Apple's Push Certificates Portal.",
      vendorCertificateNotAfter,
      ...base,
    };
  });

const sha256Hex = async (value: ArrayBuffer) =>
  Array.from(new Uint8Array(await crypto.subtle.digest("SHA-256", value)), (byte) =>
    byte.toString(16).padStart(2, "0"),
  ).join("");

const base64ToBytes = (value: string): Uint8Array | undefined => {
  if (!/^[A-Za-z0-9+/]+={0,2}$/.test(value)) return undefined;

  try {
    const binary = atob(value);
    const bytes = new Uint8Array(binary.length);

    for (let index = 0; index < binary.length; index++) bytes[index] = binary.charCodeAt(index);

    return bytes;
  } catch {
    return undefined;
  }
};

const toArrayBuffer = (bytes: Uint8Array): ArrayBuffer => {
  const buffer = new ArrayBuffer(bytes.byteLength);

  new Uint8Array(buffer).set(bytes);

  return buffer;
};

const requestProjection = (row: ApnsIdentityRequestRow) => ({
  requestId: row.id,
  plist: row.plist,
  certificateSigningRequest: row.certificateSigningRequest,
  signature: row.signature,
  certificateChain: row.certificateChain,
  issuedAt: row.createdAt.toISOString(),
});

const handleStatus = (config: ApnsIdentityConfig, request: HttpServerRequest.HttpServerRequest) =>
  Effect.gen(function* () {
    const license = yield* authenticateDeploymentLicense(request);

    if (!license) return problem("Unauthorized.", 401);

    const body = yield* bodyOf(request, OriginBody);

    if (!body) return problem("Invalid request body.", 400);

    const bound = yield* bindDeploymentLicenseOrigin(license, body.origin);

    if (!bound) return problem("Licence origin does not match.", 403);

    const db = yield* ServicesDbService;
    const now = config.now?.() ?? new Date();

    return json(yield* identityStatus(db, bound, config, now));
  });

const handleCsr = (config: ApnsIdentityConfig, request: HttpServerRequest.HttpServerRequest) =>
  Effect.gen(function* () {
    const license = yield* authenticateDeploymentLicense(request);

    if (!license) return problem("Unauthorized.", 401);

    const body = yield* bodyOf(request, CsrBody);

    if (!body) return problem("Invalid request body.", 400);

    const bound = yield* bindDeploymentLicenseOrigin(license, body.origin);

    if (!bound) return problem("Licence origin does not match.", 403);

    const now = config.now?.() ?? new Date();
    const db = yield* ServicesDbService;

    const status = yield* identityStatus(db, bound, config, now);

    if (status.state !== "approved")
      return problem(
        status.message,
        status.state === "not_subscribed"
          ? 403
          : status.state === "not_configured" || status.state === "error"
            ? 503
            : 409,
        status.state,
      );

    const bytes = base64ToBytes(body.csr);

    if (!bytes || bytes.byteLength === 0 || bytes.byteLength > 16_384)
      return problem("Invalid CSR encoding.", 400);

    const csrDer = toArrayBuffer(bytes);

    const inspected = yield* Effect.option(
      Effect.tryPromise({
        try: () => inspectApnsCsr(csrDer),
        catch: () => new Error("The CSR could not be verified."),
      }),
    );

    if (Option.isNone(inspected)) return problem("The CSR could not be verified.", 400);

    const subject = inspected.value;

    if (!subject.organization || !subject.organizationalUnit)
      return problem("The CSR is missing its organization or organizational unit.", 400);

    if (
      (body.organization !== undefined && body.organization !== subject.organization) ||
      (body.organizationalUnit !== undefined &&
        body.organizationalUnit !== subject.organizationalUnit)
    )
      return problem("The CSR subject does not match the request.", 400);

    const vendorCertificatePem = config.vendorCertificatePem;
    const vendorPrivateKeyPem = config.vendorPrivateKeyPem;

    if (!vendorCertificatePem || !vendorPrivateKeyPem)
      return problem("The vendor signing identity is not configured.", 503, "not_configured");

    const vendor = yield* Effect.option(
      Effect.tryPromise({
        try: () =>
          validateApnsVendorIdentity(
            {
              certificatePem: vendorCertificatePem,
              privateKeyPem: vendorPrivateKeyPem,
            },
            { allowSelfSigned: config.allowSelfSignedVendor },
          ),
        catch: () => new Error("The vendor signing identity is invalid."),
      }),
    );
    const vendorIdentity = Option.getOrUndefined(vendor);

    if (!vendorIdentity)
      return problem("The vendor signing identity is invalid.", 503, "error");

    const csrSha256 = yield* Effect.promise(() => sha256Hex(csrDer));
    const requestId = `apns_${csrSha256.slice(0, 32)}`;

    const existing = yield* loadApnsIdentityRequest(db, bound.id, csrSha256);

    // A retry for the same CSR and the same vendor certificate is free: return
    // the stored signature without charging the rate limit or re-signing.
    if (existing?.vendorCertificateSha256 === vendorIdentity.thumbprint)
      return json(requestProjection(existing));

    if (
      !(yield* consumeApnsIdentityRateLimit(
        db,
        bound.id,
        config.rateLimit ?? 20,
        config.rateLimitWindowSeconds ?? 60,
        now,
      ))
    )
      return json(
        {
          message: "Too many APNs CSR requests. Try again in a minute.",
          state: "error",
        },
        429,
      );

    const signed = yield* Effect.option(
      Effect.tryPromise({
        try: () =>
          buildApnsCsrPlist(csrDer, {
            certificatePem: vendorIdentity.certificatePem,
            privateKeyPem: vendorPrivateKeyPem,
          }),
        catch: () => new Error("The vendor could not sign the CSR."),
      }),
    );

    if (Option.isNone(signed))
      return problem("The vendor could not sign the CSR. Try again shortly.", 502, "error");

    const plist = signed.value;

    yield* saveApnsIdentityRequest(db, {
      id: requestId,
      licenseId: bound.id,
      csrSha256,
      organization: subject.organization,
      organizationalUnit: subject.organizationalUnit,
      plist: plist.plist,
      certificateSigningRequest: plist.certificateSigningRequest,
      signature: plist.signature,
      certificateChain: plist.certificateChain,
      vendorCertificateSha256: vendorIdentity.thumbprint,
      vendorCertificateNotAfter: vendorIdentity.notAfter,
      createdAt: existing?.createdAt ?? now,
      updatedAt: now,
    });

    const stored = yield* loadApnsIdentityRequest(db, bound.id, csrSha256);

    return stored
      ? json(requestProjection(stored))
      : problem("The vendor signature could not be recorded.", 502, "error");
  });

export const apnsIdentityRoutes = (config: ApnsIdentityConfig) =>
  Layer.mergeAll(
    HttpRouter.add("POST", "/v1/apns/identity/status", (request) => handleStatus(config, request)),
    HttpRouter.add("POST", "/v1/apns/identity/csr", (request) => handleCsr(config, request)),
  );
