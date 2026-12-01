import { Schema } from "effect";
import type { SendEmail } from "@mattrax/cloud-services";
import type { R2Bucket } from "@mattrax/enterprise-core";

/**
 * The platform bindings the shared runtime reads directly.
 *
 * Plain deployment settings are decoded by `resolveApiEnv` when the API bundle
 * loads, and the host configuration is validated before the bundle is
 * imported. These bindings have no schema there because Workers provides them
 * as objects rather than environment text, so the Node host validates the
 * objects it assembles at startup.
 */
const nonEmptyString = Schema.String.check(Schema.isMinLength(1));

const port = Schema.Number.check(
  Schema.isInt(),
  Schema.isGreaterThanOrEqualTo(1),
  Schema.isLessThanOrEqualTo(65_535),
);

const databaseSsl = Schema.Union([
  Schema.Literal(false),
  Schema.Struct({ rejectUnauthorized: Schema.Boolean }),
]);

const isStorage = (value: unknown): value is R2Bucket =>
  typeof value === "object" &&
  value !== null &&
  !Array.isArray(value) &&
  "head" in value &&
  typeof value.head === "function" &&
  "get" in value &&
  typeof value.get === "function" &&
  "put" in value &&
  typeof value.put === "function" &&
  "delete" in value &&
  typeof value.delete === "function" &&
  "list" in value &&
  typeof value.list === "function";

const isSendEmail = (value: unknown): value is SendEmail =>
  typeof value === "object" &&
  value !== null &&
  !Array.isArray(value) &&
  "send" in value &&
  typeof value.send === "function";

export const RuntimeBindings = Schema.Struct({
  HYPERDRIVE: Schema.Struct({
    host: nonEmptyString,
    port,
    // MySQL permits an empty user/password, and `DatabaseConnection` (the
    // shared decoder used for `DATABASE_URL`) accepts them. Match that so a
    // URL cannot be accepted by one path and rejected by this one.
    user: Schema.String,
    password: Schema.String,
    database: nonEmptyString,
    ssl: Schema.optional(databaseSsl),
  }),
  STORAGE: Schema.declare(isStorage),
  CF_VERSION_METADATA: Schema.Struct({ id: nonEmptyString }),
  /** Absent on a deployment that opted out of the Worker email binding. */
  EMAIL: Schema.optional(Schema.declare(isSendEmail)),
});

export type RuntimeBindings = Schema.Schema.Type<typeof RuntimeBindings>;

/** Decode the object bindings before the runtime can serve a request. */
export const decodeRuntimeBindings = (source: unknown): RuntimeBindings =>
  Schema.decodeUnknownSync(RuntimeBindings)(source);
