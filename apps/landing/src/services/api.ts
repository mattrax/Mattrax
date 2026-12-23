/**
 * The Cloud Services API served under `/services/api/v1`. Its OpenAPI document
 * is served at `/services/api/v1/openapi.json`. The signed server calls are the
 * only part Mattrax servers use; the session-backed calls serve the dashboard.
 */
import { Schema } from "effect";
import { HttpApi, HttpApiEndpoint, HttpApiGroup, OpenApi } from "effect/http-api";
import { API_PREFIX } from "./paths";

export const API_V1 = `${API_PREFIX}/v1`;

const errorFields = {
  code: Schema.String.annotate({
    description: "Stable, machine-readable error code, such as `link_revoked`. Branch on this, not on `message`.",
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
export class PaymentRequired extends Schema.TaggedError<PaymentRequired>()(
  "PaymentRequired",
  { ...errorFields, billing_url: Schema.NullOr(Schema.String) },
  {
    httpApiStatus: 402,
    description: "The organisation's billing is not active, so this cannot be done until it is.",
  },
) {}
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
  description: "A limit was hit. Retry later.",
}) {}
export class ServiceUnavailable extends Schema.TaggedError<ServiceUnavailable>()("ServiceUnavailable", errorFields, {
  httpApiStatus: 503,
  description: "Mattrax Cloud Services or one of its providers is unavailable. Retry later.",
}) {}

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

const linkId = Schema.String.annotate({ description: "The link's ID, `tl_...`." });
const orgId = Schema.String.annotate({ description: "The organisation's ID." });
const unixSeconds = Schema.Number.annotate({ description: "Unix time in seconds." });

export const LinkView = Schema.Struct({
  id: linkId,
  organization_id: orgId,
  tenant_id: Schema.String,
  tenant_name: Schema.String,
  server_origin: Schema.String.annotate({
    description: "The server's origin. For self-hosted links it is reported by the server and not verified.",
  }),
  hosted: Schema.Boolean,
  status: Schema.Literals(["active", "revoked"]),
  approved_by: Schema.String,
  approved_at: unixSeconds,
  last_heartbeat_at: Schema.NullOr(unixSeconds),
  server_version: Schema.NullOr(Schema.String),
  active_devices: Schema.Number,
  apns_expires_at: Schema.NullOr(unixSeconds),
  warnings: Schema.Array(Schema.String),
  billing_status: Schema.NullOr(Schema.Literals(["free", "active", "none", "lapsed"])),
}).annotate({ identifier: "TenantLink" });

const AllErrors = [BadRequest, Unauthorized, PaymentRequired, Forbidden, NotFound, Conflict, PayloadTooLarge, TooManyRequests, ServiceUnavailable];
const SignedEndpoint = { error: AllErrors };

export class LinksGroup extends HttpApiGroup.make("links")
  .add(
    HttpApiEndpoint.post("complete", "/tenant-links/complete", {
      payload: Schema.Struct({
        code: Schema.String.annotate({ description: "The one-time code from the callback." }),
        public_key: Schema.String.annotate({ description: "Standard base64 of the server's raw ML-DSA-65 public key." }),
        origin: Schema.String,
        tenant_id: Schema.String,
        attestation: Schema.optional(
          Schema.Struct({
            key_id: Schema.String.annotate({ description: "The platform key ID that signed." }),
            signature: Schema.String.annotate({ description: "Base64url ML-DSA-65 signature." }),
          }),
        ),
      }),
      success: Schema.Struct({
        link_id: linkId,
        organization_id: orgId,
        hosted: Schema.Boolean,
        approver: Schema.Struct({ user_id: Schema.String, email: Schema.String }),
      }),
      ...SignedEndpoint,
    }).annotateMerge(OpenApi.annotations({ summary: "Complete a link", description: "Signed by the new key. Idempotent for the same draft and key." })),
  )
  .add(
    HttpApiEndpoint.post("heartbeat", "/tenant-links/me/heartbeat", {
      payload: Schema.Struct({
        origin: Schema.String,
        version: Schema.String,
        active_devices: Schema.Number,
        apns_expires_at: Schema.NullOr(unixSeconds),
        warnings: Schema.Array(Schema.String),
      }),
      success: Schema.Struct({
        billing_status: Schema.Literals(["free", "active", "none", "lapsed"]),
        billing_url: Schema.optional(Schema.String),
      }),
      ...SignedEndpoint,
    }).annotateMerge(OpenApi.annotations({ summary: "Heartbeat", description: "Stores the server's state and returns billing status." })),
  )
  .add(
    HttpApiEndpoint.post("signApns", "/tenant-links/me/apns/sign", {
      payload: Schema.Struct({
        csr: Schema.String.annotate({ description: "Base64 of the APNs certificate signing request, in DER." }),
      }),
      success: Schema.Struct({ plist: Schema.String }),
      ...SignedEndpoint,
    }).annotateMerge(OpenApi.annotations({ summary: "Sign an APNs CSR", description: "Synchronous. Nothing is stored unless signing succeeds." })),
  )
  .add(
    HttpApiEndpoint.delete("unlink", "/tenant-links/me", {
      success: Schema.Void,
      ...SignedEndpoint,
    }).annotateMerge(OpenApi.annotations({ summary: "Revoke this link", description: "Idempotent. Stops signing and billing; access granted through the organisation claim is unaffected." })),
  ) {}

const Session = { error: AllErrors };

export class ConsoleGroup extends HttpApiGroup.make("console")
  .add(
    HttpApiEndpoint.get("listOrganizations", "/me/organizations", {
      success: Schema.Array(
        Schema.Struct({
          organization: Schema.Struct({ id: orgId, name: Schema.String, slug: Schema.String }),
          role: Schema.Literals(["owner", "admin", "member"]),
        }),
      ),
      ...Session,
    }).annotateMerge(OpenApi.annotations({ summary: "List organisations", description: "Every membership with its role." })),
  )
  .add(
    HttpApiEndpoint.get("listLinks", "/orgs/:org/links", {
      params: { org: orgId },
      success: Schema.Struct({ links: Schema.Array(LinkView), billable_devices: Schema.Number }),
      ...Session,
    }).annotateMerge(OpenApi.annotations({ summary: "List servers", description: "The organisation's tenant links, with billable devices computed live." })),
  )
  .add(
    HttpApiEndpoint.get("getLink", "/links/:link", {
      params: { link: linkId },
      success: Schema.Struct({
        ...LinkView.fields,
        approver: Schema.NullOr(Schema.Struct({ id: Schema.String, name: Schema.String, email: Schema.String })),
      }),
      ...Session,
    }).annotateMerge(OpenApi.annotations({ summary: "Get a server" })),
  )
  .add(
    HttpApiEndpoint.post("revokeLink", "/links/:link/revoke", {
      params: { link: linkId },
      success: LinkView,
      ...Session,
    }).annotateMerge(OpenApi.annotations({ summary: "Revoke a self-hosted server", description: "Owners and admins only. Hosted links can't be revoked here." })),
  )
  .add(
    HttpApiEndpoint.post("createApproval", "/link-approvals", {
      payload: Schema.Struct({
        organization_id: orgId,
        origin: Schema.String,
        tenant_id: Schema.String,
        name: Schema.String,
        key_sha256: Schema.String,
        requested_by: Schema.String,
        state: Schema.String.annotate({ description: "The opaque state the server gave the approval URL." }),
      }),
      success: Schema.Union([
        Schema.Struct({ redirect: Schema.String }),
        Schema.Struct({ checkout_url: Schema.String }),
      ]),
      ...Session,
    }).annotateMerge(OpenApi.annotations({ summary: "Approve a link", description: "Creates a draft. Returns the callback redirect, or a Stripe Checkout URL for a self-hosted link without a subscription." })),
  )
  .add(
    HttpApiEndpoint.post("finishApproval", "/link-approvals/:approval/finish", {
      params: { approval: Schema.String },
      success: Schema.Struct({ redirect: Schema.String }),
      ...Session,
    }).annotateMerge(OpenApi.annotations({ summary: "Finish an approval", description: "After Checkout. Issues the code once the subscription is live." })),
  ) {}

export class SystemGroup extends HttpApiGroup.make("system")
  .add(
    HttpApiEndpoint.get("health", "/health", {
      success: Schema.Struct({ ok: Schema.Boolean }),
    }).annotateMerge(OpenApi.annotations({ summary: "Health" })),
  ) {}

export class ServicesApi extends HttpApi.make("services")
  .add(SystemGroup)
  .add(LinksGroup)
  .add(ConsoleGroup)
  .prefix(API_V1)
  .annotateMerge(OpenApi.annotations({ title: "Mattrax Cloud Services API", version: "1" })) {}
