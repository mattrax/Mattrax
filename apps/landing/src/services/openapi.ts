/**
 * OpenAPI documents for the services API. The Worker serves Effect's
 * OpenAPI 3.1 document; `crates/services-sdk/openapi.json` holds a 3.0 copy,
 * because progenitor (which generates the Rust SDK) only reads OpenAPI 3.0.
 */
import { OpenApi } from "effect/http-api";
import { ServicesApi } from "./api";

type Json = null | boolean | number | string | Json[] | { [key: string]: Json };
type JsonObject = { [key: string]: Json };

const isObject = (value: Json | undefined): value is JsonObject =>
  typeof value === "object" && value !== null && !Array.isArray(value);

const ERROR_SCHEMA = "ApiError";

/**
 * Validation keywords the server enforces. Left in, progenitor wraps each
 * constrained string in a newtype that callers must `try_into`.
 */
const SERVER_ONLY_KEYWORDS = new Set(["maxLength", "minLength", "pattern", "minimum", "maximum"]);

/** Rewrite OpenAPI 3.1 schema constructs that 3.0 lacks. */
function downgradeSchema(value: Json): Json {
  if (Array.isArray(value)) return value.map(downgradeSchema);
  if (!isObject(value)) return value;

  const anyOf = value.anyOf;
  if (Array.isArray(anyOf) && anyOf.some((item) => isObject(item) && item.type === "null")) {
    const rest = anyOf.filter((item) => !(isObject(item) && item.type === "null"));
    const { anyOf: _, ...others } = value;
    const inner = rest.length === 1 ? (rest[0] as JsonObject) : { anyOf: rest };
    // A $ref cannot have siblings in 3.0, so nullable refs go through allOf.
    const base = "$ref" in inner ? { allOf: [inner] } : inner;
    return downgradeSchema({ ...others, ...base, nullable: true });
  }

  const out: JsonObject = {};
  for (const [key, child] of Object.entries(value)) {
    if (SERVER_ONLY_KEYWORDS.has(key) && typeof child !== "object") continue;
    // Clients must tolerate fields added later; progenitor would reject them.
    if (key === "additionalProperties" && child === false) continue;
    if (key === "const") out.enum = [child];
    else if (key === "$ref" && typeof child === "string" && child.endsWith("Encoded")) {
      out.$ref = `#/components/schemas/${ERROR_SCHEMA}`;
    } else out[key] = downgradeSchema(child);
  }
  return out;
}

const asJsonObject = (value: unknown): JsonObject => value as JsonObject;

/** The OpenAPI 3.1 document the Worker serves. */
export const openApiSpec = (): JsonObject => asJsonObject(structuredClone(OpenApi.fromApi(ServicesApi)));

/**
 * The OpenAPI 3.0 document the Rust SDK is generated from. Every error
 * response shares one `ApiError` schema, length and range limits are left
 * to the server, and operation IDs drop their group prefix
 * (`apns.createLink` becomes `createLink`).
 */
export function openApi30Spec(): JsonObject {
  const spec = downgradeSchema(openApiSpec()) as JsonObject;
  const components = spec.components as JsonObject;
  const schemas = components.schemas as JsonObject;
  for (const name of Object.keys(schemas)) {
    if (name.endsWith("Encoded")) delete schemas[name];
  }
  schemas[ERROR_SCHEMA] = {
    type: "object",
    description: "Every error response. `code` is stable; `message` can be shown to people.",
    properties: { _tag: { type: "string" }, code: { type: "string" }, message: { type: "string" } },
    required: ["code", "message"],
  };
  components.schemas = Object.fromEntries(Object.entries(schemas).sort(([a], [b]) => a.localeCompare(b)));

  for (const path of Object.values(spec.paths as JsonObject)) {
    for (const operation of Object.values(path as JsonObject)) {
      if (isObject(operation) && typeof operation.operationId === "string") {
        operation.operationId = operation.operationId.replace(/^\w+\./, "");
      }
    }
  }
  return { ...spec, openapi: "3.0.3" };
}
