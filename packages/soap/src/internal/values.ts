import { Schema } from "effect";

/**
 * A JSON-like value produced or consumed by the SOAP codec.
 *
 * The schema is the single source of truth for the recursive shape; the type is
 * derived from it so adding a primitive cannot leave the two out of step.
 */
export const SoapValueSchema = Schema.Tree(
  Schema.Union([
    Schema.String,
    Schema.Number,
    Schema.Boolean,
    Schema.BigInt,
    Schema.Null,
    Schema.Undefined,
  ]),
);

export type SoapValue = typeof SoapValueSchema.Type;

/** A mutable SOAP object while a value tree is being assembled. */
export interface SoapObject {
  [key: string]: SoapValue;
}

/** Return whether a value tree node is a non-array object. */
export function isSoapObject(value: SoapValue): value is SoapObject {
  return (
    value !== null && value !== undefined && typeof value === "object" && !Array.isArray(value)
  );
}

/** Return whether a value tree node is an array. */
export function isSoapArray(value: SoapValue): value is ReadonlyArray<SoapValue> {
  return Array.isArray(value);
}
