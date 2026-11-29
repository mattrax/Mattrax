import { Schema } from "effect";
import { OpenApi } from "effect/http-api";
import type { JsonSchema } from "effect/JsonSchema";
import { Http } from "@mattrax/enterprise-domain";
import { managementApi } from "@mattrax/management-backend-http";

/**
 * Build the API reference from the live Effect `HttpApi` definitions. The
 * served OpenAPI document is generated from the same root, so an endpoint
 * cannot exist in one and be missing from the other. `docs/api/reference/` is
 * generated output and is not committed.
 *
 * TypeDoc was evaluated and cannot be used: the workspace compiles with
 * TypeScript 7, whose native compiler does not expose the JavaScript AST that
 * TypeDoc 0.28 requires. Rendering the contract directly also documents the
 * actual wire shape rather than TypeScript implementation types.
 */

const methodNames = ["get", "put", "post", "delete", "options", "head", "patch", "trace"] as const;

export type Document = ReturnType<typeof OpenApi.fromApi>;

type Operation = NonNullable<Document["paths"][string][(typeof methodNames)[number]]>;

type Parameter = Operation["parameters"][number];

type Schemas = Document["components"]["schemas"];

/** The same root `apps/cloud` serves (plus the OpenAPI-excluded Apple MDM group). */
export const restDocument = OpenApi.fromApi(Http.enterpriseApiRoot);

export const webhookDocument = OpenApi.fromApi(managementApi);

const isString = Schema.is(Schema.String);

const isArray = Schema.is(Schema.Array(Schema.Unknown));

const isJsonArray = Schema.is(Schema.Array(Schema.Json));

const isRecord = Schema.is(Schema.Record(Schema.String, Schema.Unknown));

const isJson = Schema.is(Schema.Json);

const schemaName = (reference: string): string => reference.slice(reference.lastIndexOf("/") + 1);

const resolveReference = (schema: JsonSchema, schemas: Schemas): JsonSchema => {
  const reference = schema.$ref;

  if (isString(reference)) {
    const target = schemas[schemaName(reference)];

    if (isRecord(target)) return target;
  }

  return schema;
};

/**
 * Resolve a response schema to its variants. A single tagged error is a
 * `$ref`; several errors are an `anyOf` of references.
 */
const schemaVariants = (schema: JsonSchema, schemas: Schemas): ReadonlyArray<JsonSchema> => {
  const variants = schema.anyOf ?? schema.oneOf;
  const list = isArray(variants) ? variants.filter(isRecord) : [schema];

  return list.map((variant) => resolveReference(variant, schemas));
};

const isTaggedError = (schema: JsonSchema): boolean => {
  const properties = schema.properties;

  return isRecord(properties) && isRecord(properties._tag);
};

const errorTag = (schema: JsonSchema): string => {
  const properties = schema.properties;
  const tag = isRecord(properties) ? properties._tag : undefined;

  if (isRecord(tag)) {
    const values = tag.enum;

    if (isJsonArray(values) && isString(values[0])) return values[0];

    if (isString(tag.const)) return tag.const;
  }

  return "Error";
};

/** Escape text for a GFM table cell or prose line. */
const text = (value: string | undefined): string =>
  (value ?? "")
    .replaceAll("|", String.raw`\|`)
    .replaceAll("\n", " ")
    .trim();

const literal = (value: Schema.Json): string => {
  if (isString(value)) return JSON.stringify(value);

  if (Schema.is(Schema.Number)(value) || Schema.is(Schema.Boolean)(value)) return String(value);

  if (value === null) return "null";

  return "value";
};

/** A compact human-readable type for a JSON Schema node. */
const schemaType = (schema: JsonSchema): string => {
  const reference = schema.$ref;

  if (isString(reference)) return `\`${schemaName(reference)}\``;

  const variants = schema.anyOf ?? schema.oneOf;

  if (isArray(variants)) {
    const types = [...new Set(variants.filter(isRecord).map(schemaType))];

    return types.length > 0 ? types.join(String.raw` \| `) : "value";
  }

  const literalValues = schema.enum;

  if (isJsonArray(literalValues) && literalValues.length > 0)
    return literalValues.map(literal).join(String.raw` \| `);

  if (isJson(schema.const)) return literal(schema.const);

  const type = schema.type;

  if (type === "array") {
    const items = schema.items;

    if (!isRecord(items)) return "value[]";
    const itemType = schemaType(items);

    return itemType.includes(" ") ? `(${itemType})[]` : `${itemType}[]`;
  }

  if (type === "object" || isRecord(schema.properties)) return "object";

  return isString(type) ? type : "value";
};

const propertyRows = (
  schema: JsonSchema,
): ReadonlyArray<{ name: string; type: string; required: boolean }> => {
  const properties = schema.properties;

  if (!isRecord(properties)) return [];
  const required = isArray(schema.required) ? schema.required.filter(isString) : [];

  return Object.entries(properties)
    .filter((entry): entry is [string, JsonSchema] => isRecord(entry[1]))
    .map(([name, value]) => ({
      name,
      type: schemaType(value),
      required: required.includes(name),
    }));
};

const schemaSection = (title: string, schema: JsonSchema | undefined): string[] => {
  if (!schema) return [];
  const rows = propertyRows(schema);

  if (rows.length === 0) return [`**${title}:** ${schemaType(schema)}`, ""];

  return [
    `**${title}:** ${schemaType(schema)}`,
    "",
    "| Property | Type | Required |",
    "| --- | --- | --- |",
    ...rows.map((row) => `| \`${row.name}\` | ${row.type} | ${row.required ? "yes" : "no"} |`),
    "",
  ];
};

/**
 * Render a field type, expanding nested objects so structured errors show the
 * properties callers actually read (`current.id`, `current.updatedAt`, ...).
 */
const errorFieldType = (schema: JsonSchema, schemas: Schemas, depth = 0): string => {
  const resolved = resolveReference(schema, schemas);
  const variants = resolved.anyOf ?? resolved.oneOf;

  if (isArray(variants)) {
    const types = [
      ...new Set(
        variants.filter(isRecord).map((variant) => errorFieldType(variant, schemas, depth)),
      ),
    ];

    return types.length > 0 ? types.join(String.raw` \| `) : "value";
  }

  const properties = resolved.properties;

  if (depth < 2 && isRecord(properties) && Object.keys(properties).length > 0) {
    const required = isArray(resolved.required) ? resolved.required.filter(isString) : [];
    const fields = Object.entries(properties)
      .filter((entry): entry is [string, JsonSchema] => isRecord(entry[1]))
      .map(
        ([name, value]) =>
          `${name}${required.includes(name) ? "" : "?"}: ${errorFieldType(value, schemas, depth + 1)}`,
      );

    return `{ ${fields.join(", ")} }`;
  }

  return schemaType(resolved);
};

const errorFields = (error: JsonSchema, schemas: Schemas): ReadonlyArray<string> => {
  const properties = error.properties;

  if (!isRecord(properties)) return [];
  const required = isArray(error.required) ? error.required.filter(isString) : [];

  return Object.entries(properties)
    .filter((entry): entry is [string, JsonSchema] => entry[0] !== "_tag" && isRecord(entry[1]))
    .map(
      ([name, value]) =>
        `\`${name}${required.includes(name) ? "" : "?"}: ${errorFieldType(value, schemas, 1)}\``,
    );
};

/**
 * Render the shape of an error response. The OpenAPI schema carries the
 * `message` and any structured fields (for example `current`, `step` or
 * `reason`); printing only the `$ref` name hides them from readers. A union
 * that mixes tagged and anonymous variants keeps both rather than dropping the
 * anonymous one.
 */
const errorResponse = (schema: JsonSchema, schemas: Schemas): string | undefined => {
  const variants = schemaVariants(schema, schemas);

  if (!variants.some(isTaggedError)) return undefined;

  return variants
    .map((variant) => {
      if (!isTaggedError(variant)) return `\`${schemaType(variant)}\``;

      const fields = errorFields(variant, schemas);

      return fields.length === 0
        ? `\`${errorTag(variant)}\``
        : `\`${errorTag(variant)}\` — ${fields.join(", ")}`;
    })
    .join("<br>");
};

const responseSchema = (operation: Operation, status: string, schemas: Schemas): string => {
  const response = operation.responses[Number(status)];
  const schema = response?.content?.["application/json"]?.schema;

  if (!schema) return text(response?.description) || "—";

  if (Number(status) >= 400) {
    const error = errorResponse(schema, schemas);

    if (error) return error;
  }

  return schemaType(schema);
};

const requestSchema = (operation: Operation): JsonSchema | undefined =>
  operation.requestBody?.content?.["application/json"]?.schema;

const parameterRows = (operation: Operation, pathParameters: ReadonlyArray<Parameter>) => {
  const parameters = [...pathParameters, ...operation.parameters];

  const rows = parameters.map((parameter) => {
    // SAFETY: OpenAPI parameter schemas are JSON Schema documents; the
    // library types the field as `object` because it cannot name the dialect.
    const schema = parameter.schema as JsonSchema;

    return `| \`${parameter.name}\` | ${parameter.in} | ${parameter.required ? "yes" : "no"} | ${schemaType(schema)} |`;
  });

  return rows.length === 0
    ? []
    : ["| Parameter | In | Required | Type |", "| --- | --- | --- | --- |", ...rows, ""];
};

const renderOperation = (
  method: string,
  path: string,
  operation: Operation,
  pathParameters: ReadonlyArray<Parameter>,
  schemas: Schemas,
): string[] => {
  const lines = [
    `### \`${method.toUpperCase()} ${path}\``,
    "",
    `Operation: \`${operation.operationId}\``,
    "",
  ];

  if (operation.description) lines.push(text(operation.description), "");

  if (operation.deprecated) lines.push("> **Deprecated.**", "");

  lines.push(
    ...parameterRows(operation, pathParameters),
    ...schemaSection("Request body", requestSchema(operation)),
  );

  const statuses = Object.keys(operation.responses).sort(
    (left, right) => Number(left) - Number(right),
  );

  if (statuses.length > 0) {
    lines.push(
      "| Status | Response |",
      "| --- | --- |",
      ...statuses.map((status) => `| ${status} | ${responseSchema(operation, status, schemas)} |`),
      "",
    );
  }

  return lines;
};

export const operationCount = (document: Document): number => {
  let count = 0;

  for (const item of Object.values(document.paths)) {
    for (const method of methodNames) if (item[method]) count += 1;
  }

  return count;
};

export const renderDocument = (document: Document, heading: string, intro: string): string[] => {
  const groups = new Map<string, string[]>();

  for (const [path, item] of Object.entries(document.paths)) {
    const pathParameters = item.parameters ?? [];

    for (const method of methodNames) {
      const operation = item[method];

      if (!operation) continue;
      const tag = operation.tags[0] ?? "Endpoints";
      const lines = groups.get(tag) ?? [];

      lines.push(
        ...renderOperation(method, path, operation, pathParameters, document.components.schemas),
      );
      groups.set(tag, lines);
    }
  }

  const lines = [`# ${heading}`, "", intro, "", `**${operationCount(document)} operations.**`, ""];

  for (const tag of [...groups.keys()].sort()) {
    lines.push(`## ${tag}`, "", ...groups.get(tag)!);
  }

  return lines;
};

export const renderRestReference = (): string =>
  renderDocument(
    restDocument,
    "REST API reference",
    "Generated from `packages/enterprise-domain` (the Effect `HttpApi` contract) on every docs build. Request and response shapes are the encoded forms the API actually sends. Error rows list the tagged error and its fields. The machine-readable equivalent is served at [`/api/openapi.json`](/api/openapi).",
  ).join("\n");

export const renderManagementReference = (): string =>
  renderDocument(
    webhookDocument,
    "Management webhook reference",
    "Generated from `packages/management-backend-http`. These are the routes a customer management backend implements; Mattrax signs every request with `x-mattrax-timestamp` and `x-mattrax-signature`.",
  ).join("\n");

export const renderReferenceIndex = (): string =>
  [
    "# API reference",
    "",
    "This section is generated from the Effect `HttpApi` contracts at build time, so it cannot drift from the code.",
    "",
    "- [REST API reference](/api/reference/rest) — every route in the served OpenAPI document, including account, tenant administration, cutover, groups, dashboards, device views, onboarding, software updates, OS policy, search, software catalogue, scope tags, scripts and authentication.",
    "- [Management webhook reference](/api/reference/management) — the contract a customer management backend implements.",
    "- [OpenAPI document](/api/openapi) — the served, machine-readable specification.",
    "",
    `The REST contract currently exposes **${Object.keys(restDocument.paths).length} paths** (${operationCount(restDocument)} operations); the management webhook contract exposes **${Object.keys(webhookDocument.paths).length}**.`,
    "",
  ].join("\n");
