/**
 * The hosted Mattrax services API, served by the landing Worker under
 * `/services/api`. The OpenAPI document generated from this definition is the
 * source for the Rust SDK in `crates/services-sdk`.
 */
import { Schema } from "effect";
import { HttpApi, HttpApiEndpoint, HttpApiGroup, OpenApi } from "effect/http-api";
import { API_PREFIX } from "./paths";

export { API_PREFIX };

const errorFields = {
  /** Stable machine-readable error code, such as `rate_limited`. */
  code: Schema.String,
  /** Human-readable message that can be shown to the person. */
  message: Schema.String,
};

export class BadRequest extends Schema.TaggedError<BadRequest>()("BadRequest", errorFields, {
  httpApiStatus: 400,
}) {}
export class Unauthorized extends Schema.TaggedError<Unauthorized>()("Unauthorized", errorFields, {
  httpApiStatus: 401,
}) {}
export class PaymentRequired extends Schema.TaggedError<PaymentRequired>()("PaymentRequired", errorFields, {
  httpApiStatus: 402,
}) {}
export class Forbidden extends Schema.TaggedError<Forbidden>()("Forbidden", errorFields, {
  httpApiStatus: 403,
}) {}
export class NotFound extends Schema.TaggedError<NotFound>()("NotFound", errorFields, {
  httpApiStatus: 404,
}) {}
export class Conflict extends Schema.TaggedError<Conflict>()("Conflict", errorFields, {
  httpApiStatus: 409,
}) {}
export class PayloadTooLarge extends Schema.TaggedError<PayloadTooLarge>()("PayloadTooLarge", errorFields, {
  httpApiStatus: 413,
}) {}
export class TooManyRequests extends Schema.TaggedError<TooManyRequests>()("TooManyRequests", errorFields, {
  httpApiStatus: 429,
}) {}
export class ServiceUnavailable extends Schema.TaggedError<ServiceUnavailable>()(
  "ServiceUnavailable",
  errorFields,
  { httpApiStatus: 503 },
) {}

export type ApiError =
  | BadRequest
  | Unauthorized
  | PaymentRequired
  | Forbidden
  | NotFound
  | Conflict
  | PayloadTooLarge
  | TooManyRequests
  | ServiceUnavailable;

export class SystemGroup extends HttpApiGroup.make("system")
  .add(
    HttpApiEndpoint.get("health", "/health", {
      success: Schema.Struct({ ok: Schema.Boolean }).annotate({ identifier: "HealthResponse" }),
      error: ServiceUnavailable,
    }).annotateMerge(
      OpenApi.annotations({
        description:
          "Fails with 503 when there is no live Apple MDM vendor certificate or it expires within 7 days. Reads only the database.",
      }),
    ),
  )
  .prefix("/v1") {}

const AccountResponse = Schema.Struct({
  /** The account ID, `acc_...`. */
  id: Schema.String,
  /** Lowercase and verified. */
  email: Schema.String,
}).annotate({ identifier: "AccountResponse" });

const CheckoutResponse = Schema.Struct({
  /** Stripe Checkout, or the tenant's page on mattrax.app once there is nothing to pay for. */
  checkout_url: Schema.String,
}).annotate({ identifier: "CheckoutResponse" });

const browserOnly =
  " A browser endpoint: POSTs must carry an `Origin` header equal to the Services origin, or they fail with 403 `forbidden`.";

/** Services account login. The session is an HttpOnly cookie, so these are for mattrax.app's own pages. */
export class AuthGroup extends HttpApiGroup.make("auth")
  .add(
    HttpApiEndpoint.post("startEmailLogin", "/auth/email/start", {
      payload: Schema.Struct({ email: Schema.String.check(Schema.isMaxLength(320)) }).annotate({
        identifier: "StartEmailLoginRequest",
      }),
      success: Schema.Struct({
        /** Pass to `verifyEmailLogin` with the code from the email. */
        login_id: Schema.String,
        /** Unix seconds. */
        expires_at: Schema.Int,
      }).annotate({ identifier: "StartEmailLoginResponse" }),
      error: [BadRequest, Forbidden, TooManyRequests, ServiceUnavailable],
    }).annotateMerge(
      OpenApi.annotations({
        description:
          "Emails an 8-digit sign-in code that expires in 10 minutes. The response is the same whether or not the email has an account; the account is created on first verification. Limited per recipient, network and in total, with `retry-after` on 429." +
          browserOnly,
      }),
    ),
  )
  .add(
    HttpApiEndpoint.post("verifyEmailLogin", "/auth/email/verify", {
      payload: Schema.Struct({
        login_id: Schema.String.check(Schema.isMaxLength(64)),
        code: Schema.String.check(Schema.isMaxLength(32)),
      }).annotate({ identifier: "VerifyEmailLoginRequest" }),
      success: AccountResponse,
      error: [BadRequest, Forbidden, TooManyRequests],
    }).annotateMerge(
      OpenApi.annotations({
        description:
          "Checks the code and sets the session cookie. A code dies after 5 wrong attempts; wrong attempts are also limited per day, with `retry-after` on 429." +
          browserOnly,
      }),
    ),
  )
  .add(
    HttpApiEndpoint.get("getSession", "/auth/session", {
      success: AccountResponse,
      error: Unauthorized,
    }).annotateMerge(OpenApi.annotations({ description: "The signed-in account, or 401 `unauthenticated`." })),
  )
  .add(
    HttpApiEndpoint.post("logout", "/auth/logout", {
      error: Forbidden,
    }).annotateMerge(
      OpenApi.annotations({ description: "Ends the session, if there is one, and clears the cookie." + browserOnly }),
    ),
  )
  .prefix("/v1") {}

const AccountDetails = Schema.Struct({
  /** The account ID, `acc_...`. */
  id: Schema.String,
  /** Lowercase and verified. */
  email: Schema.String,
  /** Whether the account has a Stripe customer, so the billing portal can open. */
  has_billing: Schema.Boolean,
}).annotate({ identifier: "AccountDetails" });

const TenantSummary = Schema.Struct({
  link_id: Schema.String,
  tenant_name: Schema.String,
  server_origin: Schema.String,
  status: Schema.Literals(["pending", "active", "revoked"]),
  /** The Stripe subscription status, or `none`. */
  billing_status: Schema.String,
  /** Unix seconds. */
  created_at: Schema.Int,
}).annotate({ identifier: "TenantSummary" });

const TenantDetails = Schema.Struct({
  ...TenantSummary.fields,
  local_tenant_id: Schema.String,
  server_version: Schema.NullOr(Schema.String),
  fingerprint: Schema.String,
  subscription: Schema.NullOr(
    Schema.Struct({
      status: Schema.String,
      /** Unix seconds; the end of the free period, while there is one. */
      free_until: Schema.NullOr(Schema.Int),
      current_period_end: Schema.NullOr(Schema.Int),
      cancel_at_period_end: Schema.Boolean,
    }).annotate({ identifier: "TenantSubscription" }),
  ),
  /** True when the tenant has no live subscription and can start a new one. */
  can_resubscribe: Schema.Boolean,
  /** Unix seconds, while an unused re-key code exists. */
  rekey_code_expires_at: Schema.NullOr(Schema.Int),
}).annotate({ identifier: "TenantDetails" });

const accountTenant = { params: { id: Schema.String } };

export class AccountGroup extends HttpApiGroup.make("account")
  .add(
    HttpApiEndpoint.get("getAccount", "/account", {
      success: AccountDetails,
      error: Unauthorized,
    }).annotateMerge(OpenApi.annotations({ description: "The signed-in Services account." })),
  )
  .add(
    HttpApiEndpoint.get("listTenants", "/account/tenants", {
      success: Schema.Struct({ tenants: Schema.Array(TenantSummary) }).annotate({ identifier: "TenantList" }),
      error: Unauthorized,
    }).annotateMerge(OpenApi.annotations({ description: "The account's self-hosted tenants, newest first." })),
  )
  .add(
    HttpApiEndpoint.get("getAccountTenant", "/account/tenants/:id", {
      ...accountTenant,
      success: TenantDetails,
      error: [Unauthorized, NotFound],
    }).annotateMerge(
      OpenApi.annotations({ description: "One of the account's tenants, with its subscription read from Stripe." }),
    ),
  )
  .add(
    HttpApiEndpoint.post("createPortalSession", "/account/portal", {
      success: Schema.Struct({ url: Schema.String }).annotate({ identifier: "PortalResponse" }),
      error: [BadRequest, Unauthorized, Forbidden, ServiceUnavailable],
    }).annotateMerge(
      OpenApi.annotations({
        description: "A Stripe Customer Portal URL for the account's subscriptions and invoices." + browserOnly,
      }),
    ),
  )
  .add(
    HttpApiEndpoint.post("createTenantCheckout", "/account/tenants/:id/checkout", {
      ...accountTenant,
      success: CheckoutResponse,
      error: [BadRequest, Unauthorized, Forbidden, NotFound, ServiceUnavailable],
    }).annotateMerge(
      OpenApi.annotations({
        description:
          "A Stripe Checkout URL that starts a new subscription, with no free period, for an active tenant that has no live subscription." +
          browserOnly,
      }),
    ),
  )
  .add(
    HttpApiEndpoint.post("createRekeyCode", "/account/tenants/:id/rekey-code", {
      ...accountTenant,
      success: Schema.Struct({
        /** Pass to `mttx services link --rekey <link id> --code <code>`. Shown once. */
        code: Schema.String,
        /** Unix seconds. */
        expires_at: Schema.Int,
      }).annotate({ identifier: "RekeyCodeResponse" }),
      error: [Unauthorized, Forbidden, NotFound],
    }).annotateMerge(
      OpenApi.annotations({
        description:
          "A one-time code, valid for an hour, that lets a server take over an active tenant's link. A new code replaces the old one." +
          browserOnly,
      }),
    ),
  )
  .add(
    HttpApiEndpoint.post("revokeTenant", "/account/tenants/:id/revoke", {
      ...accountTenant,
      error: [Unauthorized, Forbidden, NotFound],
    }).annotateMerge(
      OpenApi.annotations({
        description: "Revokes the tenant's link. Its subscription cancels at the end of the period." + browserOnly,
      }),
    ),
  )
  .prefix("/v1") {}
const signedByLink =
  " Signed by the tenant link's key: `X-Mattrax-Key-Id: tl_...`, `X-Mattrax-Request-Id`, `X-Mattrax-Timestamp`, optional `X-Mattrax-Server-Version` and `Authorization: Mattrax-Signature ml-dsa-65=<base64url>`. Every response carries `Mattrax-Billing-Status`." +
  " Fails with 401 `signature_invalid`, 403 `link_key_replaced` (signed by the link's previous key), `link_revoked` or `link_not_active`, or 404 `link_not_found`.";
const signedByNewKey =
  " Signed by the new key, with `X-Mattrax-Key-Id: sha256:<hex>` naming the fingerprint of `public_key` in the body, and the other signing headers.";
const idempotent =
  " Idempotent by `X-Mattrax-Request-Id`: a retry with the same body returns the first result without counting against caps; a different body fails with 409 `request_id_reused`, and a retry while the first is still running with 409 `request_in_progress` and `retry-after`.";

/** Base64 of a raw 1952-byte ML-DSA-65 public key. */
const PublicKey = Schema.String.check(Schema.isMaxLength(4096));

export class LinksGroup extends HttpApiGroup.make("links")
  .add(
    HttpApiEndpoint.post("createLink", "/tenant-links", {
      payload: Schema.Struct({
        /** Base64 of the raw 1952-byte ML-DSA-65 public key. */
        public_key: PublicKey,
        local_tenant_id: Schema.String.check(Schema.isMaxLength(128)),
        /** 1-64 printable characters. Shown to the person approving, and in email bodies. */
        tenant_name: Schema.String.check(Schema.isMaxLength(256)),
        /** The server's origin, such as `https://mdm.example.com`. */
        server_origin: Schema.String.check(Schema.isMaxLength(2048)),
        server_version: Schema.String.check(Schema.isMaxLength(64)),
      }).annotate({ identifier: "CreateLinkRequest" }),
      success: Schema.Struct({
        /** The tenant's ID in Services, `tl_...`. */
        link_id: Schema.String,
        /** Where the admin approves the link. Null once the link is approved or active. */
        authorize_url: Schema.NullOr(Schema.String),
        /** 8 characters the admin types on the authorize page. Null once the link is approved or active. */
        user_code: Schema.NullOr(Schema.String),
        /** Unix seconds. Null once the link is active. */
        expires_at: Schema.NullOr(Schema.Int),
      }).annotate({ identifier: "CreateLinkResponse" }),
      error: [BadRequest, Unauthorized, Forbidden, Conflict, TooManyRequests],
    }).annotateMerge(
      OpenApi.annotations({
        description:
          "Creates a pending self-hosted link that expires in an hour. A repeated call with the same public key returns the same link with a new user code, or only `link_id` once it is approved or active. A key used by another link fails with 409 `public_key_in_use`. Limited per network and in total, with `retry-after` on 429." +
          signedByNewKey,
      }),
    ),
  )
  .add(
    HttpApiEndpoint.get("getLinkSummary", "/tenant-links/:id/summary", {
      params: { id: Schema.String },
      success: Schema.Struct({
        link_id: Schema.String,
        tenant_name: Schema.String,
        server_origin: Schema.String,
        /** `sha256:` and the hex SHA-256 of the link's public key, as the CLI shows it. */
        fingerprint: Schema.String,
        /** Unix seconds. */
        expires_at: Schema.Int,
        /** Whether an account has already approved it. Only that account can continue. */
        approved: Schema.Boolean,
      }).annotate({ identifier: "LinkSummary" }),
      error: NotFound,
    }).annotateMerge(
      OpenApi.annotations({ description: "For the authorize page. Answers only for pending links; others are 404 `link_not_found`." }),
    ),
  )
  .add(
    HttpApiEndpoint.post("approveLink", "/tenant-links/:id/approve", {
      params: { id: Schema.String },
      payload: Schema.Struct({
        /** Required until the link is approved. */
        user_code: Schema.optional(Schema.String.check(Schema.isMaxLength(32))),
      }).annotate({ identifier: "ApproveLinkRequest" }),
      success: CheckoutResponse,
      error: [BadRequest, Unauthorized, Forbidden, NotFound, ServiceUnavailable],
    }).annotateMerge(
      OpenApi.annotations({
        description:
          "Approves a pending link for the signed-in account and returns the Stripe Checkout URL that activates it. The approving account gets the same Checkout URL back without the code; other accounts get 403 `forbidden`. A wrong code is 403 `code_invalid`, and the fifth expires the link." +
          browserOnly,
      }),
    ),
  )
  .add(
    HttpApiEndpoint.post("denyLink", "/tenant-links/:id/deny", {
      params: { id: Schema.String },
      payload: Schema.Struct({
        user_code: Schema.optional(Schema.String.check(Schema.isMaxLength(32))),
      }).annotate({ identifier: "DenyLinkRequest" }),
      error: [BadRequest, Unauthorized, Forbidden, NotFound],
    }).annotateMerge(
      OpenApi.annotations({
        description:
          "Expires a pending link at once. Needs the user code, unless the signed-in account approved the link." + browserOnly,
      }),
    ),
  )
  .add(
    HttpApiEndpoint.post("rekeyLink", "/tenant-links/:id/rekey", {
      params: { id: Schema.String },
      payload: Schema.Struct({
        /** Base64 of the new raw ML-DSA-65 public key. */
        public_key: PublicKey,
        /** The one-time re-key code from the owner's tenant page. */
        code: Schema.String.check(Schema.isMaxLength(64)),
        server_origin: Schema.String.check(Schema.isMaxLength(2048)),
        local_tenant_id: Schema.String.check(Schema.isMaxLength(128)),
      }).annotate({ identifier: "RekeyLinkRequest" }),
      success: Schema.Struct({ link_id: Schema.String }).annotate({ identifier: "RekeyLinkResponse" }),
      error: [BadRequest, Unauthorized, Forbidden, NotFound, Conflict, TooManyRequests],
    }).annotateMerge(
      OpenApi.annotations({
        description:
          "Swaps an active self-hosted link's key for the one in the body. The code works once; a retry after a successful swap succeeds again. A wrong, expired or used code is 403 `code_invalid`. The previous key then gets 403 `link_key_replaced`." +
          signedByNewKey,
      }),
    ),
  )
  .prefix("/v1") {}

export class TenantGroup extends HttpApiGroup.make("tenant")
  .add(
    HttpApiEndpoint.get("getTenant", "/tenants/me", {
      success: Schema.Struct({
        link_id: Schema.String,
        kind: Schema.Literals(["self_hosted", "hosted"]),
        status: Schema.Literals(["pending", "active", "revoked"]),
        tenant_name: Schema.String,
        server_origin: Schema.String,
        local_tenant_id: Schema.String,
      }).annotate({ identifier: "TenantResponse" }),
      error: [BadRequest, Unauthorized, Forbidden, NotFound],
    }).annotateMerge(
      OpenApi.annotations({
        description:
          "The link's state. Never refused for billing, so a server can always learn its billing status from the header. While the link is pending this is the only call it may make, and it answers 403 `link_not_active`." +
          signedByLink,
      }),
    ),
  )
  .add(
    HttpApiEndpoint.post("signApnsCsr", "/tenants/me/apns/sign", {
      payload: Schema.Struct({
        /** Base64 of the tenant's APNs CSR in DER. */
        csr_der: Schema.String.check(Schema.isMaxLength(16_384)),
      }).annotate({ identifier: "SignApnsCsrRequest" }),
      success: Schema.Struct({
        /** Base64 of the signed plist to upload to Apple's Push Certificates Portal. */
        plist: Schema.String,
      }).annotate({ identifier: "SignApnsCsrResponse" }),
      error: [BadRequest, Unauthorized, PaymentRequired, Forbidden, NotFound, Conflict, TooManyRequests, ServiceUnavailable],
    }).annotateMerge(
      OpenApi.annotations({
        description:
          "Vendor-signs an APNs certificate request. Limited to 10 a day per tenant." + idempotent + signedByLink,
      }),
    ),
  )
  .add(
    HttpApiEndpoint.post("sendEmail", "/tenants/me/email", {
      payload: Schema.Struct({
        /** `login_code` or `apns_certificate_expiring`. */
        template_id: Schema.String.check(Schema.isMaxLength(64)),
        /** Exactly one recipient. */
        to: Schema.String.check(Schema.isMaxLength(320)),
        /** The template's params; see each template's schema. */
        params: Schema.Record(Schema.String, Schema.Unknown),
      }).annotate({ identifier: "SendEmailRequest" }),
      success: Schema.Struct({ message_id: Schema.String }).annotate({ identifier: "SendEmailResponse" }),
      error: [BadRequest, Unauthorized, PaymentRequired, Forbidden, NotFound, Conflict, TooManyRequests, ServiceUnavailable],
    }).annotateMerge(
      OpenApi.annotations({
        description:
          "Sends one templated email from Mattrax. Templates: `login_code` with `{ code }`, never refused for billing; `apns_certificate_expiring` with `{ expires_at }` (Unix seconds). Unknown templates or params that do not match are 400 `invalid_template_params`. Caps per tenant, recipient and template return 429 with `retry-after`; when the shared daily email quota runs out the answer is 503 with `retry-after` at the next UTC midnight." +
          idempotent +
          signedByLink,
      }),
    ),
  )
  .add(
    HttpApiEndpoint.delete("unlinkTenant", "/tenants/me", {
      error: [BadRequest, Unauthorized, Forbidden, NotFound],
    }).annotateMerge(
      OpenApi.annotations({
        description:
          "Revokes the link. Its subscription cancels at the end of the period. A revoked link answers `link_revoked` and cannot be re-keyed; link again to get a new one." +
          signedByLink,
      }),
    ),
  )
  .prefix("/v1") {}
export class ServicesApi extends HttpApi.make("services")
  .add(SystemGroup)
  .add(AuthGroup)
  .add(AccountGroup)
  .add(LinksGroup)
  .add(TenantGroup)
  .prefix(API_PREFIX)
  .annotateMerge(
    OpenApi.annotations({
      title: "Mattrax services",
      description: "Hosted services used by self-hosted and cloud Mattrax servers.",
      version: "1",
    }),
  ) {}