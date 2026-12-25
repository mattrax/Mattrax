import { Schema } from "effect";

const errorFields = {
  code: Schema.String.annotate({
    description: "Stable, machine-readable error code, such as `not_allowed`. Branch on this, not on `message`.",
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
  | Forbidden
  | NotFound
  | Conflict
  | PayloadTooLarge
  | TooManyRequests
  | ServiceUnavailable;
