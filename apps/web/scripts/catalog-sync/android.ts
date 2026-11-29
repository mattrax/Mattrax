import { Schema } from "effect";
import type { Collection, Property, PropertyEnumValue, PropertyType } from "./catalog.ts";
import { cleanText, fetchJson, SourceError } from "./util.ts";

const DISCOVERY = "https://androidmanagement.googleapis.com/$discovery/rest?version=v1";

const MAX_DEPTH = 5;

/** One entry in Google's discovery document `schemas` map. */
type AndroidSchema = {
  readonly $ref?: string;
  readonly type?: string;
  readonly format?: string;
  readonly description?: string;
  readonly deprecated?: boolean;
  readonly enum?: ReadonlyArray<string>;
  readonly enumDescriptions?: ReadonlyArray<string>;
  readonly properties?: Record<string, AndroidSchema>;
  readonly items?: AndroidSchema;
};

const AndroidSchema: Schema.Codec<AndroidSchema> = Schema.suspend(() =>
  Schema.Struct({
    $ref: Schema.optional(Schema.String),
    type: Schema.optional(Schema.String),
    format: Schema.optional(Schema.String),
    description: Schema.optional(Schema.String),
    deprecated: Schema.optional(Schema.Boolean),
    enum: Schema.optional(Schema.Array(Schema.String)),
    enumDescriptions: Schema.optional(Schema.Array(Schema.String)),
    properties: Schema.optional(Schema.Record(Schema.String, AndroidSchema)),
    items: Schema.optional(AndroidSchema),
  }),
);

type DiscoveryDocument = {
  readonly revision?: string;
  readonly schemas?: Record<string, AndroidSchema>;
};

const DiscoveryDocument = Schema.Struct({
  revision: Schema.optional(Schema.String),
  schemas: Schema.optional(Schema.Record(Schema.String, AndroidSchema)),
});

type Context = {
  readonly schemas: Record<string, AndroidSchema>;
  readonly seen: Set<string>;
  readonly depth: number;
};

/**
 * Decode Google's discovery document at the fetch boundary. A shape change in
 * the generated API description becomes a `SourceError` here rather than an
 * undefined schema deep inside the property walk.
 */
export const parseAndroidDiscovery = (value: unknown): DiscoveryDocument => {
  try {
    return Schema.decodeUnknownSync(DiscoveryDocument)(value);
  } catch (cause) {
    throw new SourceError(DISCOVERY, "invalid discovery document", cause);
  }
};

/** camelCase / snake_case → "Title Case" for a friendlier label. */
const humanize = (key: string): string => {
  const spaced = key
    .replace(/([a-z0-9])([A-Z])/g, "$1 $2")
    .replace(/[_-]+/g, " ")
    .trim();

  return spaced.charAt(0).toUpperCase() + spaced.slice(1);
};

const mapType = (schema: AndroidSchema): PropertyType => {
  if (schema.format === "date-time") return "date";

  if (schema.format === "byte") return "data";

  switch (schema.type) {
    case "integer":
      return "integer";
    case "number":
      return "real";
    case "boolean":
      return "boolean";
    case "array":
      return "array";
    case "object":
      return "dictionary";
    case "string":
      return schema.enum?.length ? "enum" : "string";
    default:
      return "unknown";
  }
};

const enumValues = (schema: AndroidSchema): PropertyEnumValue[] | undefined => {
  if (!schema.enum?.length) return undefined;

  return schema.enum.map((value, index) => ({
    value,
    description: cleanText(schema.enumDescriptions?.[index], 600) || undefined,
  }));
};

const itemEnum = (schema: AndroidSchema, ctx: Context): PropertyEnumValue[] | undefined => {
  const items = schema.items;

  if (!items) return undefined;

  const resolved = items.$ref ? ctx.schemas[items.$ref] : items;

  return resolved ? enumValues(resolved) : undefined;
};

const resolveChildren = (
  schema: AndroidSchema,
  path: string,
  ctx: Context,
): Property[] | undefined => {
  if (ctx.depth > MAX_DEPTH) return undefined;

  if (schema.type === "object" && schema.properties) {
    return Object.entries(schema.properties).map(([key, child]) =>
      toProperty(key, child, path, { ...ctx, depth: ctx.depth + 1 }),
    );
  }

  if (schema.type === "array" && schema.items) {
    const itemRef = schema.items.$ref;

    if (itemRef) {
      if (ctx.seen.has(itemRef)) return undefined;

      const target = ctx.schemas[itemRef];

      if (!target?.properties) return undefined;

      const seen = new Set(ctx.seen).add(itemRef);

      return Object.entries(target.properties).map(([key, child]) =>
        toProperty(key, child, `${path}[0]`, { ...ctx, seen, depth: ctx.depth + 1 }),
      );
    }

    if (schema.items.type === "object" && schema.items.properties) {
      return Object.entries(schema.items.properties).map(([key, child]) =>
        toProperty(key, child, `${path}[0]`, { ...ctx, depth: ctx.depth + 1 }),
      );
    }
  }

  return undefined;
};

const toProperty = (key: string, schema: AndroidSchema, path: string, ctx: Context): Property => {
  const resolved = schema.$ref ? ctx.schemas[schema.$ref] : schema;
  const combined: AndroidSchema = { ...resolved, ...schema, $ref: undefined };
  const type = mapType(combined);
  const nextPath = path ? `${path}.${key}` : key;
  const children = resolveChildren(combined, nextPath, ctx);

  return {
    key,
    name: humanize(key),
    type: children?.length && type === "array" ? "array" : type,
    description: cleanText(combined.description, 3000),
    deprecated: combined.deprecated || undefined,
    enum: enumValues(combined) ?? itemEnum(combined, ctx),
    address: nextPath,
    children,
  };
};

export const loadAndroid = async (): Promise<{
  collections: Collection[];
  revision: string | undefined;
}> => {
  const discovery = parseAndroidDiscovery(await fetchJson(DISCOVERY, "android/discovery"));
  const policy = discovery.schemas?.Policy;

  if (!policy?.properties) {
    throw new SourceError(DISCOVERY, "Policy schema missing from discovery document");
  }

  const ctx: Context = {
    schemas: discovery.schemas ?? {},
    seen: new Set(),
    depth: 0,
  };

  const properties = Object.entries(policy.properties).map(([key, schema]) =>
    toProperty(key, schema, "", ctx),
  );

  const collection: Collection = {
    id: "android/policy/Policy",
    platform: "android",
    kind: "policy",
    surface: "policy",
    identifier: "Policy",
    name: "Policy",
    description:
      cleanText(policy.description, 2000) ||
      "The Android Management API Policy resource. Applied to an enterprise through enterprises.policies.patch.",
    properties,
    source:
      "https://developers.google.com/android/management/reference/rest/v1/enterprises.policies",
  };

  return { collections: [collection], revision: discovery.revision };
};
