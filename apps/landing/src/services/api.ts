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

export type ApiError = BadRequest | Forbidden | NotFound | PayloadTooLarge | TooManyRequests | ServiceUnavailable;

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

export class ServicesApi extends HttpApi.make("services")
  .add(SystemGroup)
  .prefix(API_PREFIX)
  .annotateMerge(
    OpenApi.annotations({
      title: "Mattrax services",
      description: "Hosted services used by self-hosted and cloud Mattrax servers.",
      version: "1",
    }),
  ) {}