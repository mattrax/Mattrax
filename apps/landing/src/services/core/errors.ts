import { HttpServerResponse } from "effect/http";
import type { ApiError } from "./api";

const STATUS: Record<ApiError["_tag"], number> = {
  BadRequest: 400,
  Unauthorized: 401,
  Forbidden: 403,
  NotFound: 404,
  Conflict: 409,
  PayloadTooLarge: 413,
  TooManyRequests: 429,
  ServiceUnavailable: 503,
};

export const errorResponse = (error: ApiError) =>
  HttpServerResponse.jsonUnsafe(
    { _tag: error._tag, code: error.code, message: error.message },
    { status: STATUS[error._tag] },
  );
