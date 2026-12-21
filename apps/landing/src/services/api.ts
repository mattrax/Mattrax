/**
 * The hosted Mattrax services API, served by the landing Worker under
 * `/services/api`. The OpenAPI document generated from this definition is the
 * source for the Rust SDK in `crates/services-sdk` and for the Scalar docs at
 * `/services/api/docs`.
 *
 * Comments are not carried into the OpenAPI document, so document with
 * annotations: every endpoint has a `summary` (its name in the docs) and a
 * `description`, and every group, schema and field has a `description`.
 */
import { Schema } from "effect";
import { HttpApi, HttpApiEndpoint, HttpApiGroup, OpenApi } from "effect/http-api";
import { API_PREFIX } from "./paths";

export { API_PREFIX };

const errorFields = {
  code: Schema.String.annotate({
    description: "Stable, machine-readable error code, such as `rate_limited`. Branch on this, not on `message`.",
  }),
  message: Schema.String.annotate({ description: "Human-readable explanation that can be shown to a person." }),
};

export class BadRequest extends Schema.TaggedError<BadRequest>()("BadRequest", errorFields, {
  httpApiStatus: 400,
  description: "The request is malformed or a field is invalid.",
}) {}
export class Unauthorized extends Schema.TaggedError<Unauthorized>()("Unauthorized", errorFields, {
  httpApiStatus: 401,
  description: "The caller is not signed in, or the request signature is missing or invalid.",
}) {}
export class PaymentRequired extends Schema.TaggedError<PaymentRequired>()("PaymentRequired", errorFields, {
  httpApiStatus: 402,
  description: "The tenant has no active Mattrax Services subscription.",
}) {}
export class Forbidden extends Schema.TaggedError<Forbidden>()("Forbidden", errorFields, {
  httpApiStatus: 403,
  description: "The caller may not do this, or a code is wrong, expired or used.",
}) {}
export class NotFound extends Schema.TaggedError<NotFound>()("NotFound", errorFields, {
  httpApiStatus: 404,
  description: "The resource does not exist or the caller cannot see it.",
}) {}
export class Conflict extends Schema.TaggedError<Conflict>()("Conflict", errorFields, {
  httpApiStatus: 409,
  description: "The request clashes with existing state or an earlier request.",
}) {}
export class PayloadTooLarge extends Schema.TaggedError<PayloadTooLarge>()("PayloadTooLarge", errorFields, {
  httpApiStatus: 413,
  description: "The request body is too large.",
}) {}
export class TooManyRequests extends Schema.TaggedError<TooManyRequests>()("TooManyRequests", errorFields, {
  httpApiStatus: 429,
  description: "A rate limit was hit. Retry after the number of seconds in the `retry-after` header.",
}) {}
export class ServiceUnavailable extends Schema.TaggedError<ServiceUnavailable>()(
  "ServiceUnavailable",
  errorFields,
  {
    httpApiStatus: 503,
    description: "Mattrax Services or one of its providers is unavailable. Retry later.",
  },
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

/** An endpoint's name in the docs, and Markdown paragraphs that explain it. */
const docs = (summary: string, ...paragraphs: Array<string>) =>
  OpenApi.annotations({ summary, description: paragraphs.join("\n\n") });

/** A Markdown list of the error codes an endpoint returns. */
const errors = (...lines: Array<string>) => `**Errors**\n\n${lines.map((line) => `- ${line}`).join("\n")}`;

const noAuth = "**Authentication:** none.";
const originAuth = "**Authentication:** none, but the request must carry an `Origin` header equal to the Services origin.";
const sessionAuth = "**Authentication:** Services account session cookie.";
const browserAuth =
  "**Authentication:** Services account session cookie, and an `Origin` header equal to the Services origin.";
const linkAuth =
  "**Authentication:** signed by the tenant link's current key, with `X-Mattrax-Key-Id: tl_...`. See *Signed requests*. Every response carries the `Mattrax-Billing-Status` header.";
const newKeyAuth =
  "**Authentication:** signed by the new key, with `X-Mattrax-Key-Id: sha256:<hex>` naming the fingerprint of `public_key` in the body. See *Signed requests*.";
const platformAuth =
  "**Authentication:** signed by the Cloud platform key, with `X-Mattrax-Key-Id: platform:1` or `platform:2`. See *Signed requests*. Every response for a known tenant link carries the `Mattrax-Billing-Status` header.";
const idempotent =
  "**Idempotency:** keyed by `X-Mattrax-Request-Id`. A retry with the same body returns the first result and does not count against limits.";

const unauthenticated = "401 `unauthenticated`: there is no valid session.";
const badOrigin = "403 `forbidden`: the `Origin` header is missing or wrong.";
const noSuchTenant = "404 `link_not_found`: the account has no tenant with this ID.";
const notPending = "404 `link_not_found`: the link does not exist, was denied or has expired.";
const signatureErrors = [
  "401 `signature_invalid`: the signature headers are missing or invalid, or the timestamp is more than 5 minutes off.",
];
const linkErrors = [
  ...signatureErrors,
  "403 `link_key_replaced`: signed by the link's previous key, after a re-key.",
  "403 `link_revoked`: the link was revoked.",
  "403 `link_not_active`: the link is still pending.",
  "404 `link_not_found`: the link does not exist.",
];
const idempotencyErrors = [
  "409 `request_id_reused`: the request ID was used before with a different body.",
  "409 `request_in_progress`: the first request with this ID is still running. Retry after `retry-after`.",
];
const platformErrors = [
  ...signatureErrors,
  "403 `forbidden`: the request is not signed with a configured Cloud platform key.",
];

const unixSeconds = (description: string) => Schema.Int.annotate({ description: `${description} Unix seconds.` });
const nullableUnixSeconds = (description: string) =>
  Schema.NullOr(Schema.Int).annotate({ description: `${description} Unix seconds.` });

const accountId = Schema.String.annotate({ description: "Services account ID, `acc_...`." });
const accountEmail = Schema.String.annotate({ description: "The account's verified email address, in lowercase." });
const linkId = Schema.String.annotate({ description: "Tenant link ID, `tl_...`. Identifies the tenant in Services." });
const tenantName = Schema.String.annotate({ description: "The tenant's display name." });
const serverOrigin = Schema.String.annotate({
  description: "Origin of the Mattrax server that holds the link, such as `https://mdm.example.com`.",
});
const localTenantId = Schema.String.annotate({ description: "The tenant's ID on its own Mattrax server." });
const linkStatus = Schema.Literals(["pending", "active", "revoked"]).annotate({
  description: "`pending` until an account approves the link and completes checkout, then `active` until it is revoked.",
});
const fingerprint = Schema.String.annotate({
  description: "`sha256:` and the lowercase hex SHA-256 of the link's public key, as `mttx` shows it.",
});
const publicKey = Schema.String.check(Schema.isMaxLength(4096)).annotate({
  description: "Base64 of the server's new raw 1952-byte ML-DSA-65 public key.",
});
const newServerOrigin = Schema.String.check(Schema.isMaxLength(2048)).annotate({
  description: "The server's origin, such as `https://mdm.example.com`, with no path.",
});
const newLocalTenantId = Schema.String.check(Schema.isMaxLength(128)).annotate({
  description: "The tenant's ID on its own Mattrax server. 1-128 printable ASCII characters.",
});
const linkIdParam = { params: { id: linkId } };

export class SystemGroup extends HttpApiGroup.make("system")
  .add(
    HttpApiEndpoint.get("health", "/health", {
      success: Schema.Struct({
        ok: Schema.Boolean.annotate({ description: "Always `true`. An unhealthy service answers 503 instead." }),
      }).annotate({ identifier: "HealthResponse", description: "Mattrax Services is healthy." }),
      error: ServiceUnavailable,
    }).annotateMerge(
      docs(
        "Check health",
        "Reports whether Mattrax Services can sign Apple push certificate requests. Reads only the database.",
        noAuth,
        errors("503 `services_unavailable`: there is no live Apple MDM vendor certificate, or it expires within 7 days."),
      ),
    ),
  )
  .prefix("/v1")
  .annotateMerge(OpenApi.annotations({ title: "System", description: "Health checks for monitoring Mattrax Services." })) {}

const AccountResponse = Schema.Struct({
  id: accountId,
  email: accountEmail,
}).annotate({ identifier: "AccountResponse", description: "The signed-in Services account." });

export class AuthGroup extends HttpApiGroup.make("auth")
  .add(
    HttpApiEndpoint.post("startEmailLogin", "/auth/email/start", {
      payload: Schema.Struct({
        email: Schema.String.check(Schema.isMaxLength(320)).annotate({
          description: "Email address to send the sign-in code to.",
        }),
      }).annotate({ identifier: "StartEmailLoginRequest", description: "Who to send a sign-in code to." }),
      success: Schema.Struct({
        login_id: Schema.String.annotate({
          description: "Identifies this sign-in attempt. Send it to *Verify email sign-in code* with the emailed code.",
        }),
        expires_at: unixSeconds("When the code expires."),
      }).annotate({ identifier: "StartEmailLoginResponse", description: "A sign-in code was sent." }),
      error: [BadRequest, Forbidden, TooManyRequests, ServiceUnavailable],
    }).annotateMerge(
      docs(
        "Start email sign-in",
        "Emails an 8-digit sign-in code that expires in 10 minutes. The response is the same whether or not the email has a Services account; the account is created when the code is first verified.",
        originAuth,
        errors(
          "400 `invalid_request`: the email address is not valid.",
          badOrigin,
          "429 `rate_limited`: too many codes for this recipient or network, or in total.",
          "503 `services_unavailable`: the email could not be sent.",
        ),
      ),
    ),
  )
  .add(
    HttpApiEndpoint.post("verifyEmailLogin", "/auth/email/verify", {
      payload: Schema.Struct({
        login_id: Schema.String.check(Schema.isMaxLength(64)).annotate({
          description: "`login_id` from *Start email sign-in*.",
        }),
        code: Schema.String.check(Schema.isMaxLength(32)).annotate({ description: "The 8-digit code from the email." }),
      }).annotate({ identifier: "VerifyEmailLoginRequest", description: "A sign-in attempt and its code." }),
      success: AccountResponse,
      error: [BadRequest, Forbidden, TooManyRequests],
    }).annotateMerge(
      docs(
        "Verify email sign-in code",
        "Checks the emailed code and, if it is right, starts a session by setting an HttpOnly session cookie. A code stops working after 5 wrong attempts.",
        originAuth,
        errors(
          "400 `invalid_request`: the code is not 8 digits.",
          "403 `code_invalid`: the code is wrong or has expired.",
          badOrigin,
          "429 `rate_limited`: too many wrong attempts today.",
        ),
      ),
    ),
  )
  .add(
    HttpApiEndpoint.get("getSession", "/auth/session", {
      success: AccountResponse,
      error: Unauthorized,
    }).annotateMerge(
      docs("Get current session", "Returns the account the session cookie belongs to.", sessionAuth, errors(unauthenticated)),
    ),
  )
  .add(
    HttpApiEndpoint.post("logout", "/auth/logout", {
      error: Forbidden,
    }).annotateMerge(
      docs("Sign out", "Ends the session, if there is one, and clears the session cookie.", originAuth, errors(badOrigin)),
    ),
  )
  .prefix("/v1")
  .annotateMerge(
    OpenApi.annotations({
      title: "Sign-in",
      description:
        "Sign in to a Services account with a code sent by email. The session is an HttpOnly cookie, so these endpoints are for mattrax.app's own pages.",
    }),
  ) {}

const AccountDetails = Schema.Struct({
  id: accountId,
  email: accountEmail,
  has_billing: Schema.Boolean.annotate({
    description: "Whether the account has a Stripe customer, so *Open billing portal* works.",
  }),
}).annotate({ identifier: "AccountDetails", description: "The signed-in Services account." });

const TenantSummary = Schema.Struct({
  link_id: linkId,
  tenant_name: tenantName,
  server_origin: serverOrigin,
  status: linkStatus,
  billing_status: Schema.String.annotate({
    description: "Stripe subscription status, such as `trialing`, `active` or `past_due`, or `none` without one.",
  }),
  created_at: unixSeconds("When the link was created."),
}).annotate({ identifier: "TenantSummary", description: "A self-hosted tenant linked to the account." });

const TenantSubscription = Schema.Struct({
  status: Schema.String.annotate({ description: "Stripe subscription status, such as `trialing`, `active` or `canceled`." }),
  free_until: nullableUnixSeconds("End of the free period, or `null` once it is over."),
  current_period_end: nullableUnixSeconds("End of the current billing period."),
  cancel_at_period_end: Schema.Boolean.annotate({
    description: "Whether the subscription ends at `current_period_end` instead of renewing.",
  }),
}).annotate({ identifier: "TenantSubscription", description: "A tenant's subscription, read from Stripe." });

const TenantDetails = Schema.Struct({
  ...TenantSummary.fields,
  local_tenant_id: localTenantId,
  server_version: Schema.NullOr(Schema.String).annotate({
    description: "Mattrax version the server last reported, or `null` if it has not reported one.",
  }),
  fingerprint,
  subscription: Schema.NullOr(TenantSubscription).annotate({
    description: "The tenant's subscription, or `null` if it has never had one.",
  }),
  can_resubscribe: Schema.Boolean.annotate({
    description: "Whether the tenant has no live subscription, so *Start tenant checkout* can start a new one.",
  }),
  rekey_code_expires_at: nullableUnixSeconds("When the unused re-key code expires, or `null` if there is none."),
}).annotate({ identifier: "TenantDetails", description: "A self-hosted tenant linked to the account, with its billing." });

const CheckoutResponse = Schema.Struct({
  checkout_url: Schema.String.annotate({
    description: "Stripe Checkout URL to send the person to, or the tenant's page on mattrax.app once there is nothing to pay for.",
  }),
}).annotate({ identifier: "CheckoutResponse", description: "Where to send the person next." });

const PortalResponse = Schema.Struct({
  url: Schema.String.annotate({ description: "Stripe Customer Portal URL to send the person to." }),
}).annotate({ identifier: "PortalResponse", description: "A billing portal session." });

const RekeyLinkResponse = Schema.Struct({ link_id: linkId }).annotate({
  identifier: "RekeyLinkResponse",
  description: "The link now belongs to the new key.",
});

export class AccountGroup extends HttpApiGroup.make("account")
  .add(
    HttpApiEndpoint.get("getAccount", "/account", {
      success: AccountDetails,
      error: Unauthorized,
    }).annotateMerge(docs("Get account", "Returns the signed-in Services account.", sessionAuth, errors(unauthenticated))),
  )
  .add(
    HttpApiEndpoint.get("listTenants", "/account/tenants", {
      success: Schema.Struct({
        tenants: Schema.Array(TenantSummary).annotate({ description: "The account's tenants, newest first." }),
      }).annotate({ identifier: "TenantList", description: "The account's self-hosted tenants." }),
      error: Unauthorized,
    }).annotateMerge(
      docs("List tenants", "Lists the self-hosted tenants linked to the account, newest first.", sessionAuth, errors(unauthenticated)),
    ),
  )
  .add(
    HttpApiEndpoint.get("getAccountTenant", "/account/tenants/:id", {
      ...linkIdParam,
      success: TenantDetails,
      error: [Unauthorized, NotFound],
    }).annotateMerge(
      docs(
        "Get tenant",
        "Returns one of the account's tenants, with its subscription read from Stripe.",
        sessionAuth,
        errors(unauthenticated, noSuchTenant),
      ),
    ),
  )
  .add(
    HttpApiEndpoint.post("createPortalSession", "/account/portal", {
      success: PortalResponse,
      error: [BadRequest, Unauthorized, Forbidden, ServiceUnavailable],
    }).annotateMerge(
      docs(
        "Open billing portal",
        "Creates a Stripe Customer Portal session where the person manages the account's subscriptions, payment methods and invoices.",
        browserAuth,
        errors(
          "400 `invalid_request`: the account has no Stripe customer yet.",
          unauthenticated,
          badOrigin,
          "503 `services_unavailable`: Stripe is unavailable.",
        ),
      ),
    ),
  )
  .add(
    HttpApiEndpoint.post("createTenantCheckout", "/account/tenants/:id/checkout", {
      ...linkIdParam,
      success: CheckoutResponse,
      error: [BadRequest, Unauthorized, Forbidden, NotFound, ServiceUnavailable],
    }).annotateMerge(
      docs(
        "Start tenant checkout",
        "Creates a Stripe Checkout session that starts a new subscription, with no free period, for an active tenant that has no live subscription.",
        browserAuth,
        errors(
          "400 `invalid_request`: the tenant already has a live subscription.",
          unauthenticated,
          badOrigin,
          "403 `forbidden`: the account has no billing profile.",
          "403 `link_revoked`, `link_not_active`: the tenant is not active.",
          noSuchTenant,
          "503 `services_unavailable`: Stripe is unavailable.",
        ),
      ),
    ),
  )
  .add(
    HttpApiEndpoint.post("createRekeyCode", "/account/tenants/:id/rekey-code", {
      ...linkIdParam,
      success: Schema.Struct({
        code: Schema.String.annotate({
          description: "One-time code for `mttx services link --rekey <link id> --code <code>`. Shown only once.",
        }),
        expires_at: unixSeconds("When the code expires."),
      }).annotate({ identifier: "RekeyCodeResponse", description: "A new re-key code." }),
      error: [Unauthorized, Forbidden, NotFound],
    }).annotateMerge(
      docs(
        "Create re-key code",
        "Creates a one-time code, valid for an hour, that lets a server take over an active tenant's link with *Re-key tenant link*. A new code replaces any earlier one.",
        browserAuth,
        errors(unauthenticated, badOrigin, "403 `link_revoked`, `link_not_active`: the tenant is not active.", noSuchTenant),
      ),
    ),
  )
  .add(
    HttpApiEndpoint.post("revokeTenant", "/account/tenants/:id/revoke", {
      ...linkIdParam,
      error: [Unauthorized, Forbidden, NotFound],
    }).annotateMerge(
      docs(
        "Revoke tenant",
        "Revokes the tenant's link, so its server can no longer use Mattrax Services. The subscription is cancelled at the end of the current period. A revoked link cannot be restored; link the tenant again instead.",
        browserAuth,
        errors(unauthenticated, badOrigin, "403 `link_not_active`: the link is still pending.", noSuchTenant),
      ),
    ),
  )
  .prefix("/v1")
  .annotateMerge(
    OpenApi.annotations({
      title: "Account",
      description: "The signed-in Services account, its self-hosted tenants and their billing. Used by mattrax.app's own pages.",
    }),
  ) {}

const userCode = (description: string) =>
  Schema.optional(Schema.String.check(Schema.isMaxLength(32)).annotate({ description }));

export class LinksGroup extends HttpApiGroup.make("links")
  .add(
    HttpApiEndpoint.post("createLink", "/tenant-links", {
      payload: Schema.Struct({
        public_key: publicKey,
        local_tenant_id: newLocalTenantId,
        tenant_name: Schema.String.check(Schema.isMaxLength(256)).annotate({
          description: "The tenant's display name. 1-64 printable characters. Shown to the person approving, and in emails.",
        }),
        server_origin: newServerOrigin,
        server_version: Schema.String.check(Schema.isMaxLength(64)).annotate({ description: "The server's Mattrax version." }),
      }).annotate({ identifier: "CreateLinkRequest", description: "The server and tenant asking to be linked." }),
      success: Schema.Struct({
        link_id: linkId,
        authorize_url: Schema.NullOr(Schema.String).annotate({
          description: "Page where an admin approves the link. `null` once the link is approved or active.",
        }),
        user_code: Schema.NullOr(Schema.String).annotate({
          description: "8-character code the admin types on the approval page. `null` once the link is approved or active.",
        }),
        expires_at: nullableUnixSeconds("When the pending link expires, or `null` once it is active."),
      }).annotate({ identifier: "CreateLinkResponse", description: "The pending link and how to approve it." }),
      error: [BadRequest, Unauthorized, Forbidden, Conflict, TooManyRequests],
    }).annotateMerge(
      docs(
        "Create tenant link",
        "Starts linking a self-hosted tenant to Mattrax Services. The link stays pending until an admin approves it at `authorize_url` and completes checkout, and expires after an hour.",
        "Calling again with the same public key returns the same link with a new user code, or only `link_id` once it is approved or active.",
        newKeyAuth,
        errors(
          ...signatureErrors,
          "409 `public_key_in_use`: the key belongs to another link.",
          "429 `rate_limited`: too many links from this network, or in total.",
        ),
      ),
    ),
  )
  .add(
    HttpApiEndpoint.get("getLinkSummary", "/tenant-links/:id/summary", {
      ...linkIdParam,
      success: Schema.Struct({
        link_id: linkId,
        tenant_name: tenantName,
        server_origin: serverOrigin,
        fingerprint,
        expires_at: unixSeconds("When the pending link expires."),
        approved: Schema.Boolean.annotate({
          description: "Whether an account has already approved the link. Only that account can continue.",
        }),
      }).annotate({ identifier: "LinkSummary", description: "A pending link, as the approval page shows it." }),
      error: NotFound,
    }).annotateMerge(
      docs(
        "Get pending link",
        "Returns what the approval page shows about a pending link, so the admin can check it matches what `mttx` printed.",
        noAuth,
        errors(notPending),
      ),
    ),
  )
  .add(
    HttpApiEndpoint.post("approveLink", "/tenant-links/:id/approve", {
      ...linkIdParam,
      payload: Schema.Struct({
        user_code: userCode("The user code `mttx` printed. Required until the link is approved."),
      }).annotate({ identifier: "ApproveLinkRequest", description: "Proof that the admin started the link." }),
      success: CheckoutResponse,
      error: [BadRequest, Unauthorized, Forbidden, NotFound, ServiceUnavailable],
    }).annotateMerge(
      docs(
        "Approve tenant link",
        "Approves a pending link for the signed-in account and returns the Stripe Checkout URL that activates it. The approving account can call this again without the code to get the URL back.",
        browserAuth,
        errors(
          "400 `invalid_request`: `user_code` is missing.",
          unauthenticated,
          badOrigin,
          "403 `forbidden`: another account already approved the link, or this account has no billing profile.",
          "403 `code_invalid`: the user code is wrong. The fifth wrong code expires the link.",
          "403 `link_revoked`: the link was revoked.",
          notPending,
          "503 `services_unavailable`: Stripe is unavailable.",
        ),
      ),
    ),
  )
  .add(
    HttpApiEndpoint.post("denyLink", "/tenant-links/:id/deny", {
      ...linkIdParam,
      payload: Schema.Struct({
        user_code: userCode("The user code `mttx` printed. Not needed if the signed-in account approved the link."),
      }).annotate({ identifier: "DenyLinkRequest", description: "Proof that the admin started the link." }),
      error: [BadRequest, Unauthorized, Forbidden, NotFound],
    }).annotateMerge(
      docs(
        "Deny tenant link",
        "Expires a pending link at once, so it can never be approved.",
        browserAuth,
        errors(
          "400 `invalid_request`: `user_code` is missing.",
          unauthenticated,
          badOrigin,
          "403 `forbidden`: another account approved the link.",
          "403 `code_invalid`: the user code is wrong.",
          notPending,
        ),
      ),
    ),
  )
  .add(
    HttpApiEndpoint.post("rekeyLink", "/tenant-links/:id/rekey", {
      ...linkIdParam,
      payload: Schema.Struct({
        public_key: publicKey,
        code: Schema.String.check(Schema.isMaxLength(64)).annotate({
          description: "The one-time code from *Create re-key code*.",
        }),
        server_origin: newServerOrigin,
        local_tenant_id: newLocalTenantId,
      }).annotate({ identifier: "RekeyLinkRequest", description: "The new key and server taking over the link." }),
      success: RekeyLinkResponse,
      error: [BadRequest, Unauthorized, Forbidden, NotFound, Conflict, TooManyRequests],
    }).annotateMerge(
      docs(
        "Re-key tenant link",
        "Moves an active self-hosted link to a new key, such as when the tenant moves to a new server. Requests signed by the previous key then fail with 403 `link_key_replaced`.",
        "The code works once, but a retry after a successful swap succeeds again.",
        newKeyAuth,
        errors(
          ...signatureErrors,
          "403 `code_invalid`: the code is wrong, expired or already used.",
          "403 `link_revoked`, `link_not_active`: the link is not active.",
          "404 `link_not_found`: the link does not exist.",
          "409 `public_key_in_use`: the key belongs to another link.",
          "429 `rate_limited`: too many attempts from this network.",
        ),
      ),
    ),
  )
  .prefix("/v1")
  .annotateMerge(
    OpenApi.annotations({
      title: "Tenant links",
      description:
        "Link a self-hosted tenant to Mattrax Services. `mttx services link` creates a pending link, an admin approves it on mattrax.app and completes checkout, and the link becomes active.",
    }),
  ) {}

export class TenantGroup extends HttpApiGroup.make("tenant")
  .add(
    HttpApiEndpoint.get("getTenant", "/tenants/me", {
      success: Schema.Struct({
        link_id: linkId,
        kind: Schema.Literals(["self_hosted", "hosted"]).annotate({
          description: "`self_hosted` for a tenant on its own server, `hosted` for a Mattrax Cloud tenant.",
        }),
        status: linkStatus,
        tenant_name: tenantName,
        server_origin: serverOrigin,
        local_tenant_id: localTenantId,
      }).annotate({ identifier: "TenantResponse", description: "The tenant link that signed the request." }),
      error: [BadRequest, Unauthorized, Forbidden, NotFound],
    }).annotateMerge(
      docs(
        "Get linked tenant",
        "Returns the state of the link that signed the request. It is never refused for billing, so a server can always read its billing status from the `Mattrax-Billing-Status` header.",
        "While the link is pending this is the only endpoint the server may call, and it answers 403 `link_not_active`.",
        linkAuth,
        errors(...linkErrors),
      ),
    ),
  )
  .add(
    HttpApiEndpoint.post("signApnsCsr", "/tenants/me/apns/sign", {
      payload: Schema.Struct({
        csr_der: Schema.String.check(Schema.isMaxLength(16_384)).annotate({
          description: "Base64 of the tenant's APNs certificate signing request, in DER.",
        }),
      }).annotate({ identifier: "SignApnsCsrRequest", description: "An APNs certificate signing request." }),
      success: Schema.Struct({
        plist: Schema.String.annotate({
          description: "Base64 of the signed request to upload to Apple's Push Certificates Portal.",
        }),
      }).annotate({ identifier: "SignApnsCsrResponse", description: "The vendor-signed request." }),
      error: [BadRequest, Unauthorized, PaymentRequired, Forbidden, NotFound, Conflict, TooManyRequests, ServiceUnavailable],
    }).annotateMerge(
      docs(
        "Sign APNs certificate request",
        "Signs the tenant's APNs certificate signing request with Mattrax's Apple MDM vendor certificate, so the tenant can get a push certificate from Apple.",
        linkAuth,
        idempotent,
        errors(
          "400 `invalid_request`: the CSR is not a valid RSA-2048 or stronger PKCS#10 request.",
          "402 `billing_required`: the tenant has no active subscription.",
          ...linkErrors,
          ...idempotencyErrors,
          "429 `rate_limited`: more than 10 requests today for this tenant.",
          "503 `services_unavailable`: there is no live vendor certificate.",
        ),
      ),
    ),
  )
  .add(
    HttpApiEndpoint.post("sendEmail", "/tenants/me/email", {
      payload: Schema.Struct({
        template_id: Schema.String.check(Schema.isMaxLength(64)).annotate({
          description: "The email template: `login_code`, `apns_certificate_expiring` or `cloud_device_limit`.",
        }),
        to: Schema.String.check(Schema.isMaxLength(320)).annotate({ description: "The one recipient's email address." }),
        params: Schema.Record(Schema.String, Schema.Unknown).annotate({
          description:
            "The template's parameters: `{ code }` for `login_code`, `{ expires_at }` in Unix seconds for `apns_certificate_expiring`, and `{ active_devices }` as a positive count for `cloud_device_limit`.",
        }),
      }).annotate({ identifier: "SendEmailRequest", description: "A templated email to send." }),
      success: Schema.Struct({
        message_id: Schema.String.annotate({ description: "ID of the sent message." }),
      }).annotate({ identifier: "SendEmailResponse", description: "The email was accepted for delivery." }),
      error: [BadRequest, Unauthorized, PaymentRequired, Forbidden, NotFound, Conflict, TooManyRequests, ServiceUnavailable],
    }).annotateMerge(
      docs(
        "Send email",
        "Sends one templated email from Mattrax on the tenant's behalf. `login_code` is never refused for billing, so people can always sign in.",
        linkAuth,
        idempotent,
        errors(
          "400 `invalid_template_params`: the template is unknown or the params do not match it.",
          "402 `billing_required`: the tenant has no active subscription.",
          ...linkErrors,
          ...idempotencyErrors,
          "429 `rate_limited`: too many emails for this tenant, recipient or template.",
          "503 `services_unavailable`: the shared daily email quota is used up. `retry-after` points at the next UTC midnight.",
        ),
      ),
    ),
  )
  .add(
    HttpApiEndpoint.delete("unlinkTenant", "/tenants/me", {
      error: [BadRequest, Unauthorized, Forbidden, NotFound],
    }).annotateMerge(
      docs(
        "Unlink tenant",
        "Revokes the link that signed the request. The subscription is cancelled at the end of the current period. A revoked link answers 403 `link_revoked` and cannot be re-keyed; link the tenant again to get a new one.",
        linkAuth,
        errors(...linkErrors),
      ),
    ),
  )
  .prefix("/v1")
  .annotateMerge(
    OpenApi.annotations({
      title: "Linked tenant",
      description: "Called by a Mattrax server about its own tenant link, signed with the link's key.",
    }),
  ) {}

const CreateHostedLinkRequest = Schema.Struct({
  public_key: publicKey,
  local_tenant_id: newLocalTenantId,
  tenant_name: Schema.String.check(Schema.isMaxLength(256)).annotate({
    description: "The tenant's display name. 1-64 printable characters. Shown in emails.",
  }),
  server_origin: newServerOrigin,
  server_version: Schema.String.check(Schema.isMaxLength(64)).annotate({ description: "The server's Mattrax version." }),
}).annotate({ identifier: "CreateHostedLinkRequest", description: "The Cloud tenant and server asking for a hosted link." });

const CreateHostedLinkResponse = Schema.Struct({ link_id: linkId }).annotate({
  identifier: "CreateHostedLinkResponse",
  description: "The active hosted link. Repeating the call with the same public key returns the same link.",
});

const RekeyHostedLinkRequest = Schema.Struct({
  public_key: publicKey,
  replaces: Schema.String.check(Schema.isMaxLength(128)).annotate({
    description: "`sha256:<hex>` fingerprint of the hosted link's current public key.",
  }),
}).annotate({ identifier: "RekeyHostedLinkRequest", description: "The new key and the key it replaces." });

const ReportHostedUsageRequest = Schema.Struct({
  period_start: unixSeconds("Start of the billing period being reported."),
  active_devices: Schema.Int.annotate({
    description: "Distinct devices active in the period. A non-negative integer.",
  }),
}).annotate({ identifier: "ReportHostedUsageRequest", description: "A Cloud tenant's active device count for a billing period." });

const ReportHostedUsageResponse = Schema.Struct({
  period_start: unixSeconds("Start of the current billing period, read from the Stripe subscription item."),
  period_end: unixSeconds("End of the current billing period, read from the Stripe subscription item."),
}).annotate({ identifier: "ReportHostedUsageResponse", description: "The current billing period from Stripe." });

export class CloudGroup extends HttpApiGroup.make("cloud")
  .add(
    HttpApiEndpoint.post("createHostedLink", "/internal/cloud/tenants", {
      payload: CreateHostedLinkRequest,
      success: CreateHostedLinkResponse,
      error: [BadRequest, Unauthorized, Forbidden, Conflict],
    }).annotateMerge(
      docs(
        "Create hosted link",
        "Creates an active hosted link for a Mattrax Cloud tenant, with no Services account and no subscription. A repeated call with the same public key returns the same link.",
        platformAuth,
        errors(
          ...platformErrors,
          "400 `invalid_request`: a field is invalid or `public_key` is not a raw 1952-byte ML-DSA-65 public key in base64.",
          "409 `public_key_in_use`: the key belongs to another link, including a self-hosted link.",
        ),
      ),
    ),
  )
  .add(
    HttpApiEndpoint.post("createHostedCheckout", "/internal/cloud/tenants/:id/checkout", {
      ...linkIdParam,
      success: CheckoutResponse,
      error: [BadRequest, Unauthorized, Forbidden, NotFound, ServiceUnavailable],
    }).annotateMerge(
      docs(
        "Start hosted checkout",
        "Returns a Stripe Checkout URL for adding billing to a Cloud tenant, reusing its open Checkout session. The session uses the metered Cloud device price with no trial, and returns to the tenant's server origin.",
        platformAuth,
        errors(
          ...platformErrors,
          "403 `link_revoked`: the hosted link was revoked.",
          "404 `link_not_found`: the hosted link does not exist.",
          "503 `services_unavailable`: Stripe is unavailable.",
        ),
      ),
    ),
  )
  .add(
    HttpApiEndpoint.post("createHostedPortal", "/internal/cloud/tenants/:id/portal", {
      ...linkIdParam,
      success: PortalResponse,
      error: [BadRequest, Unauthorized, Forbidden, NotFound, ServiceUnavailable],
    }).annotateMerge(
      docs(
        "Open hosted billing portal",
        "Creates a Stripe Customer Portal session for a Cloud tenant, returning to the tenant's server origin.",
        platformAuth,
        errors(
          ...platformErrors,
          "403 `link_revoked`: the hosted link was revoked.",
          "404 `link_not_found`: the hosted link does not exist.",
          "503 `services_unavailable`: Stripe is unavailable.",
        ),
      ),
    ),
  )
  .add(
    HttpApiEndpoint.post("rekeyHostedLink", "/internal/cloud/tenants/:id/rekey", {
      ...linkIdParam,
      payload: RekeyHostedLinkRequest,
      success: RekeyLinkResponse,
      error: [BadRequest, Unauthorized, Forbidden, NotFound, Conflict],
    }).annotateMerge(
      docs(
        "Re-key hosted link",
        "Moves an active hosted link to a new device key when `replaces` matches its current key's fingerprint. A retry whose key is already installed succeeds; the old key then answers 403 `link_key_replaced`.",
        platformAuth,
        errors(
          ...platformErrors,
          "400 `invalid_request`: `public_key` is invalid or `replaces` is not a fingerprint.",
          "403 `link_revoked`: the hosted link was revoked.",
          "404 `link_not_found`: the hosted link does not exist.",
          "409 `key_mismatch`: `replaces` is not the link's current key fingerprint.",
          "409 `public_key_in_use`: the new key belongs to another link.",
        ),
      ),
    ),
  )
  .add(
    HttpApiEndpoint.put("reportHostedUsage", "/internal/cloud/tenants/:id/usage", {
      ...linkIdParam,
      payload: ReportHostedUsageRequest,
      success: ReportHostedUsageResponse,
      error: [BadRequest, Unauthorized, PaymentRequired, Forbidden, NotFound, ServiceUnavailable],
    }).annotateMerge(
      docs(
        "Report hosted usage",
        "Reports a Cloud tenant's count of active devices to Stripe's metered price for a billing period. `period_start` must be the current period start or an earlier start within the last 35 days; the meter event is timestamped no later than one second before that period ended.",
        platformAuth,
        errors(
          ...platformErrors,
          "400 `invalid_request`: `active_devices` is negative, `period_start` is too old or in the future, or another field is invalid.",
          "402 `billing_required`: the hosted tenant has no billing subscription.",
          "403 `link_revoked`: the hosted link was revoked.",
          "404 `link_not_found`: the hosted link does not exist.",
          "503 `services_unavailable`: Stripe is unavailable or did not return the billing period.",
        ),
      ),
    ),
  )
  .prefix("/v1")
  .annotateMerge(
    OpenApi.annotations({
      title: "Cloud platform",
      description: "Called by the Mattrax Cloud platform for hosted tenants, signed with the platform key.",
    }),
  ) {}

const apiDescription = `Hosted services for self-hosted and cloud Mattrax servers: tenant linking, billing, Apple push certificate signing and email.

## Authentication

Each endpoint's description names the scheme it uses.

- **Session cookie.** mattrax.app's own pages sign in with *Start email sign-in* and *Verify email sign-in code*, which set an HttpOnly cookie. POST requests must also carry an \`Origin\` header equal to the Services origin.
- **Signed requests.** A Mattrax server signs each request with its tenant link's ML-DSA-65 key.
- **None.** A few endpoints are public.

## Signed requests

A signed request carries these headers:

- \`X-Mattrax-Key-Id\`: \`tl_...\` for the link's current key, \`sha256:<hex>\` for the fingerprint of the key in the body when creating or re-keying a link, or \`platform:1\` / \`platform:2\` for the Cloud platform key.
- \`X-Mattrax-Request-Id\`: a unique ID for the request, reused only to retry it.
- \`X-Mattrax-Timestamp\`: Unix seconds, within 5 minutes of Services' clock.
- \`X-Mattrax-Server-Version\` (optional): the server's Mattrax version.
- \`Authorization: Mattrax-Signature ml-dsa-65=<base64url>\`: the signature.

The signature covers these lines joined by \`\\n\`: \`MATTRAX-SERVICES-SIG-V1\`, the uppercase method, the raw path and query, the timestamp, the request ID, the lowercase hex SHA-256 of the body, and the key ID.

Responses to *Linked tenant* endpoints and Cloud endpoints for a known tenant link carry a \`Mattrax-Billing-Status\` header with the tenant's subscription status.

## Errors

Every error has the same body: a stable \`code\` to branch on and a \`message\` that can be shown to people. Any endpoint can answer 400 \`invalid_request\` for a malformed request and 413 \`too_large\` for an oversized body. Rate-limited responses (429) carry \`retry-after\` in seconds.`;

export class ServicesApi extends HttpApi.make("services")
  .add(SystemGroup)
  .add(AuthGroup)
  .add(AccountGroup)
  .add(LinksGroup)
  .add(TenantGroup)
  .add(CloudGroup)
  .prefix(API_PREFIX)
  .annotateMerge(
    OpenApi.annotations({
      title: "Mattrax Services API",
      description: apiDescription,
      version: "1",
    }),
  ) {}