import { Schema } from "effect";

/**
 * The private RSA JSON Web Key stored for an APNs signing certificate.
 *
 * The value is encrypted at rest, so what comes back is untrusted text. Decode
 * it instead of asserting `JsonWebKey`: a truncated, symmetric or non-RSA key
 * then fails here, at the storage boundary, rather than inside
 * `crypto.subtle.importKey` while a device is waiting for a push.
 *
 * Only the fields Web Crypto needs for an RSA private key are modelled; the
 * decoder drops unrelated members so a stored key cannot smuggle extra
 * properties into `importKey`.
 */
export const ApnsPrivateKeyJwk = Schema.Struct({
  kty: Schema.Literal("RSA"),
  n: Schema.String,
  e: Schema.String,
  d: Schema.String,
  p: Schema.optional(Schema.String),
  q: Schema.optional(Schema.String),
  dp: Schema.optional(Schema.String),
  dq: Schema.optional(Schema.String),
  qi: Schema.optional(Schema.String),
  alg: Schema.optional(Schema.String),
  kid: Schema.optional(Schema.String),
  use: Schema.optional(Schema.String),
  ext: Schema.optional(Schema.Boolean),
});

export type ApnsPrivateKeyJwk = typeof ApnsPrivateKeyJwk.Type;
