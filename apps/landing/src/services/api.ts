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
export class Forbidden extends Schema.TaggedError<Forbidden>()("Forbidden", errorFields, {
  httpApiStatus: 403,
}) {}
export class NotFound extends Schema.TaggedError<NotFound>()("NotFound", errorFields, {
  httpApiStatus: 404,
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

export type ApiError = BadRequest | Unauthorized | Forbidden | NotFound | PayloadTooLarge | TooManyRequests | ServiceUnavailable;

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

export class AccountGroup extends HttpApiGroup.make("account")
  .add(
    HttpApiEndpoint.get("getAccount", "/account", {
      success: AccountResponse,
      error: Unauthorized,
    }).annotateMerge(OpenApi.annotations({ description: "The signed-in Services account." })),
  )
  .prefix("/v1") {}

export class ServicesApi extends HttpApi.make("services")
  .add(SystemGroup)
  .add(AuthGroup)
  .add(AccountGroup)
  .prefix(API_PREFIX)
  .annotateMerge(
    OpenApi.annotations({
      title: "Mattrax services",
      description: "Hosted services used by self-hosted and cloud Mattrax servers.",
      version: "1",
    }),
  ) {}