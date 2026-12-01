import { Schema as AuthSchema } from "@yielded/auth";
import { Schema } from "effect";

/**
 * The one email-address schema for request boundaries.
 *
 * It reuses the sign-in identity's Email schema, so the address accepted here
 * is exactly the address that can later sign in: ordinary ASCII addresses
 * only, trimmed and fully lowercased before the identity key is compared.
 * Unlike that schema this one decodes back to a plain `string`, so shared
 * HTTP API contracts keep encoding and decoding as JSON strings rather than a
 * branded type.
 *
 * Internationalized addresses are deferred until the identity layer supports
 * them; accepting one here would create an account nothing else can sign in to.
 */
export const EmailAddress = Schema.String.check(Schema.isMaxLength(320)).pipe(
  Schema.decodeTo(AuthSchema.Email),
  Schema.decodeTo(Schema.String),
);

export type EmailAddress = typeof EmailAddress.Type;
