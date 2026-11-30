import { Data, Schema } from "effect";

export class PlistParseError extends Data.TaggedError("PlistParseError")<{
  message: string;
  cause?: unknown;
}> {}

export class PlistSerializeError extends Data.TaggedError("PlistSerializeError")<{
  message: string;
  cause?: unknown;
}> {}

/**
 * A property-list value. The recursive shape is declared once, by the schema;
 * the TypeScript type is derived from it.
 */
export const PlistValue = Schema.Tree(
  Schema.Union([
    Schema.String,
    Schema.Finite,
    Schema.Boolean,
    Schema.Date,
    Schema.Uint8Array,
    Schema.instanceOf(ArrayBuffer),
  ]),
);

export type PlistValue = typeof PlistValue.Type;
