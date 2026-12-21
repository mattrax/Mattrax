/**
 * The hosted Mattrax services API, served by the landing Worker under
 * `/services/api`. The OpenAPI document generated from this definition is the
 * source for the Rust SDK in `crates/services-sdk`.
 */
import { Schema } from "effect";
import { HttpApi, HttpApiEndpoint, HttpApiGroup, OpenApi } from "effect/http-api";
import { API_PREFIX } from "./paths";

export { API_PREFIX };

/** Query parameter carrying a link's poll token. */
export const POLL_TOKEN_QUERY = "poll_token";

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
export class Forbidden extends Schema.TaggedError<Forbidden>()("Forbidden", errorFields, {
  httpApiStatus: 403,
}) {}
export class NotFound extends Schema.TaggedError<NotFound>()("NotFound", errorFields, {
  httpApiStatus: 404,
}) {}
export class Conflict extends Schema.TaggedError<Conflict>()("Conflict", errorFields, {
  httpApiStatus: 409,
}) {}
export class Gone extends Schema.TaggedError<Gone>()("Gone", errorFields, { httpApiStatus: 410 }) {}
export class TooManyRequests extends Schema.TaggedError<TooManyRequests>()("TooManyRequests", errorFields, {
  httpApiStatus: 429,
}) {}
export class BadGateway extends Schema.TaggedError<BadGateway>()("BadGateway", errorFields, {
  httpApiStatus: 502,
}) {}
export class ServiceUnavailable extends Schema.TaggedError<ServiceUnavailable>()(
  "ServiceUnavailable",
  errorFields,
  { httpApiStatus: 503 },
) {}

export type ApiError =
  | BadRequest
  | Unauthorized
  | Forbidden
  | NotFound
  | Conflict
  | Gone
  | TooManyRequests
  | BadGateway
  | ServiceUnavailable;

export const LinkState = Schema.Literals(["pending", "signed", "expired", "denied"]).annotate({
  identifier: "LinkState",
});
export type LinkState = typeof LinkState.Type;

/** Unix time in seconds. */
const UnixSeconds = Schema.Int;

export const CreateLinkRequest = Schema.Struct({
  /** Base64-encoded PKCS#10 CSR DER for an RSA-2048 or stronger key. */
  csr_der: Schema.String.check(Schema.isMaxLength(24 * 1024)),
  /** Tenant name shown to the person approving the request. */
  tenant_name: Schema.String.check(Schema.isMaxLength(1024)),
  /** Origin of the Mattrax server that created the request. */
  server_origin: Schema.String.check(Schema.isMaxLength(1024)),
}).annotate({ identifier: "CreateLinkRequest" });

export const CreateLinkResponse = Schema.Struct({
  link_id: Schema.String,
  /** Secret needed to read the link's status. Returned only once. */
  poll_token: Schema.String,
  /** Page where a person verifies their email and approves the request. */
  verification_url: Schema.String,
  expires_at: UnixSeconds,
}).annotate({ identifier: "CreateLinkResponse" });

export const SendEmailRequest = Schema.Struct({
  email: Schema.String.check(Schema.isMaxLength(1024)),
  turnstile_token: Schema.String.check(Schema.isMaxLength(4096)),
}).annotate({ identifier: "SendEmailRequest" });

export const SendEmailResponse = Schema.Struct({
  ok: Schema.Boolean,
  /** When the emailed code expires. */
  expires_at: UnixSeconds,
}).annotate({ identifier: "SendEmailResponse" });

export const VerifyCodeRequest = Schema.Struct({
  email: Schema.String.check(Schema.isMaxLength(1024)),
  code: Schema.String.check(Schema.isMaxLength(64)),
  turnstile_token: Schema.String.check(Schema.isMaxLength(4096)),
}).annotate({ identifier: "VerifyCodeRequest" });

export const VerifyCodeResponse = Schema.Struct({
  /** Short-lived token that authorises approving this link. */
  session_token: Schema.String,
  expires_at: UnixSeconds,
}).annotate({ identifier: "VerifyCodeResponse" });

export const ApproveRequest = Schema.Struct({
  session_token: Schema.String.check(Schema.isMaxLength(256)),
}).annotate({ identifier: "ApproveRequest" });

export const ApproveResponse = Schema.Struct({
  state: LinkState,
}).annotate({ identifier: "ApproveResponse" });

export const LinkStatusResponse = Schema.Struct({
  id: Schema.String,
  state: LinkState,
  tenant_name: Schema.String,
  server_origin: Schema.String,
  /** Lowercase hex SHA-256 of the CSR DER. */
  csr_fingerprint: Schema.String,
  verified_email: Schema.NullOr(Schema.String),
  expires_at: UnixSeconds,
  /** Base64-encoded signed Apple Push CSR plist, once signed. */
  plist: Schema.NullOr(Schema.String),
}).annotate({ identifier: "LinkStatusResponse" });

/** What the verification page shows. Contains nothing that grants access. */
export const LinkSummaryResponse = Schema.Struct({
  id: Schema.String,
  state: LinkState,
  tenant_name: Schema.String,
  server_origin: Schema.String,
  csr_fingerprint: Schema.String,
  verified_email: Schema.NullOr(Schema.String),
  expires_at: UnixSeconds,
  /** Public Turnstile site key for the page's human check. */
  turnstile_site_key: Schema.String,
}).annotate({ identifier: "LinkSummaryResponse" });

const linkId = { id: Schema.String.check(Schema.isMaxLength(128)) };

export class ApnsGroup extends HttpApiGroup.make("apns")
  .add(
    HttpApiEndpoint.post("createLink", "/links", {
      payload: CreateLinkRequest,
      success: CreateLinkResponse,
      error: [BadRequest, TooManyRequests, ServiceUnavailable],
    }).annotateMerge(OpenApi.annotations({ description: "Create a signing link for a tenant's push certificate CSR. Rate limited per IP." })),
    HttpApiEndpoint.post("sendEmail", "/links/:id/email", {
      params: linkId,
      payload: SendEmailRequest,
      success: SendEmailResponse,
      error: [BadRequest, Forbidden, NotFound, Conflict, Gone, TooManyRequests, BadGateway, ServiceUnavailable],
    }).annotateMerge(OpenApi.annotations({ description: "Email a 6-digit verification code. Requires a Turnstile token." })),
    HttpApiEndpoint.post("verifyCode", "/links/:id/verify", {
      params: linkId,
      payload: VerifyCodeRequest,
      success: VerifyCodeResponse,
      error: [BadRequest, Forbidden, NotFound, Conflict, Gone, TooManyRequests, BadGateway, ServiceUnavailable],
    }).annotateMerge(OpenApi.annotations({ description: "Check the emailed code and return a short-lived session token." })),
    HttpApiEndpoint.post("approve", "/links/:id/approve", {
      params: linkId,
      payload: ApproveRequest,
      success: ApproveResponse,
      error: [Unauthorized, NotFound, Conflict, Gone, BadGateway, ServiceUnavailable],
    }).annotateMerge(OpenApi.annotations({ description: "Sign the CSR with the vendor key. Idempotent once signed." })),
    HttpApiEndpoint.get("getLink", "/links/:id", {
      params: linkId,
      query: { [POLL_TOKEN_QUERY]: Schema.String.check(Schema.isMaxLength(256)) },
      success: LinkStatusResponse,
      error: [Forbidden, NotFound, ServiceUnavailable],
    }).annotateMerge(OpenApi.annotations({ description: "Read the link's state and, once signed, the plist. Requires the poll token." })),
    HttpApiEndpoint.get("getLinkSummary", "/links/:id/summary", {
      params: linkId,
      success: LinkSummaryResponse,
      error: [NotFound, ServiceUnavailable],
    }).annotate(OpenApi.Exclude, true),
  )
  .prefix("/v1/apns")
  .annotateMerge(
    OpenApi.annotations({
      title: "Apple Push certificates",
      description: "Vendor signing of Apple MDM push certificate requests after a person verifies their email.",
    }),
  ) {}

export class SystemGroup extends HttpApiGroup.make("system")
  .add(
    HttpApiEndpoint.get("health", "/health", {
      success: Schema.Struct({ ok: Schema.Boolean }).annotate({ identifier: "HealthResponse" }),
      error: ServiceUnavailable,
    }).annotateMerge(OpenApi.annotations({ description: "Fails with 503 when the vendor identity is missing or invalid." })),
  ) {}

export class ServicesApi extends HttpApi.make("services")
  .add(ApnsGroup)
  .add(SystemGroup)
  .prefix(API_PREFIX)
  .annotateMerge(
    OpenApi.annotations({
      title: "Mattrax services",
      description: "Hosted services used by self-hosted and cloud Mattrax servers.",
      version: "1",
    }),
  ) {}
