import { Effect, Schema } from "effect";
import { OAuth } from "effect/oauth";

export class TokenError extends Schema.TaggedError<TokenError>()("TokenError", {
  message: Schema.String,
  reason: Schema.Literals(["malformed", "invalid_signature", "invalid_payload", "crypto"]),
  cause: Schema.optional(Schema.Defect()),
}) {}

const bytesToBase64Url = (bytes: Uint8Array) =>
  btoa(String.fromCharCode(...bytes))
    .replaceAll("+", "-")
    .replaceAll("/", "_")
    .replaceAll("=", "");

const base64UrlToBytes = (value: string) =>
  Uint8Array.from(atob(value.replaceAll("-", "+").replaceAll("_", "/")), (char) =>
    char.charCodeAt(0),
  );

/**
 * Fields every signed token carries. They are the only guarantee a verifier
 * may make before it knows which purpose it is reading.
 */
const BaseTokenFields = {
  sub: Schema.String,
  email: Schema.String,
  exp: Schema.Number,
} as const;

const tokenSchema = <Purpose extends string, Fields extends Schema.Struct.Fields>(
  purpose: Purpose,
  fields: Fields,
) =>
  Schema.Struct({
    ...BaseTokenFields,
    purpose: Schema.Literal(purpose),
    ...fields,
  });

/**
 * One schema per token purpose. A flow adds a field to its own member instead
 * of widening a shared record, and a verifier for one purpose cannot even see
 * the fields another one carries.
 *
 * The SSR members keep their nested dashboard payload opaque here: the web
 * Worker decodes that shape with the same `SsrTokenPayload` schema from
 * `@mattrax/enterprise-domain`, so the token codec only owns the fields that
 * decide whether the token is an SSR token at all.
 */
export const TokenSchemas = {
  "step-up-grant": tokenSchema("step-up-grant", {
    sid: Schema.String,
    action: Schema.String,
    method: Schema.String,
    credentialId: Schema.optional(Schema.String),
  }),
  "step-up-flow": tokenSchema("step-up-flow", {
    sid: Schema.String,
    action: Schema.String,
    flowId: Schema.String,
    verifier: Schema.String,
    requestBindingExpiresAtMillis: Schema.Number,
  }),
  // Keep these token-level fields in sync with `SsrTokenPayload` in
  // `@mattrax/enterprise-domain`; that schema owns the nested account and
  // tenant shapes and is applied after this member verifies.
  ssr: tokenSchema("ssr", {
    sid: Schema.String,
    ch: Schema.String,
    name: Schema.String,
    emailVerified: Schema.Boolean,
    iat: Schema.Number,
    ver: Schema.String,
    account: Schema.Unknown,
    tenants: Schema.optional(Schema.Array(Schema.Unknown)),
  }),
  "ssr-rev": tokenSchema("ssr-rev", {
    sid: Schema.String,
    ver: Schema.String,
    iat: Schema.Number,
  }),
  "sso-assertion": tokenSchema("sso-assertion", {
    tenantId: Schema.String,
    jti: Schema.String,
  }),
  "sso-state": tokenSchema("sso-state", {
    // The OAuth transaction carries the PKCE verifier, state and nonce. The
    // signed token is the only copy the browser holds between redirects.
    transaction: OAuth.Transaction,
    returnTo: Schema.optional(Schema.String),
  }),
  "apple-byod-sso-state": tokenSchema("apple-byod-sso-state", {
    tenantId: Schema.String,
    transaction: OAuth.Transaction,
    challengeId: Schema.String,
  }),
  "ade-profile": tokenSchema("ade-profile", {
    tenantId: Schema.String,
    serial: Schema.String,
    profileUuid: Schema.String,
  }),
  "android-signup": tokenSchema("android-signup", {
    nonce: Schema.String,
  }),
  "email-verify-code": tokenSchema("email-verify-code", {
    codeHash: Schema.String,
  }),
  "email-verify": tokenSchema("email-verify", {}),
  /**
   * Short-lived credential for a tenant realtime stream. Reconnects present it
   * instead of repeating session, membership and RBAC resolution; it carries
   * the tenant so it can never be replayed against another one, and the
   * account revision so a credential change revokes it.
   */
  "realtime-stream": tokenSchema("realtime-stream", {
    tenantId: Schema.String,
    ver: Schema.String,
    sid: Schema.String,
  }),
} as const;

export type TokenPurpose = keyof typeof TokenSchemas;

export type TokenPayloadFor<Purpose extends TokenPurpose> = Schema.Schema.Type<
  (typeof TokenSchemas)[Purpose]
>;

/** The discriminated union of every signed token member. */
export type TokenPayload = {
  [Purpose in TokenPurpose]: TokenPayloadFor<Purpose>;
}[TokenPurpose];

/** A verifier must name at least one purpose. */
export type TokenPurposes = readonly [TokenPurpose, ...TokenPurpose[]];

const schemaFor = (purposes: TokenPurposes) =>
  purposes.length === 1
    ? TokenSchemas[purposes[0]]
    : Schema.Union(purposes.map((purpose) => TokenSchemas[purpose]));

const cryptoError = (cause: unknown) =>
  new TokenError({ message: "The token could not be processed", reason: "crypto", cause });

/**
 * Sign one purpose-specific member. The payload's `purpose` literal selects
 * the member at compile time, so a caller cannot accidentally sign fields from
 * another flow. This only serialises the payload with `JSON.stringify`; it
 * does not run the member schema at runtime.
 */
export const signToken = Effect.fnUntraced(function* <Purpose extends TokenPurpose>(
  secret: string,
  payload: TokenPayloadFor<Purpose>,
) {
  const body = yield* Effect.try({
    try: () => bytesToBase64Url(new TextEncoder().encode(JSON.stringify(payload))),
    catch: (cause) =>
      new TokenError({ message: "The token payload is invalid", reason: "invalid_payload", cause }),
  });

  const key = yield* Effect.tryPromise({
    try: () =>
      crypto.subtle.importKey(
        "raw",
        new TextEncoder().encode(secret),
        { name: "HMAC", hash: "SHA-256" },
        false,
        ["sign"],
      ),
    catch: cryptoError,
  });

  const signature = yield* Effect.tryPromise({
    try: () => crypto.subtle.sign("HMAC", key, new TextEncoder().encode(body)),
    catch: cryptoError,
  });

  return `${body}.${bytesToBase64Url(new Uint8Array(signature))}`;
});

const verifyTokenImpl = Effect.fnUntraced(function* (
  secret: string,
  token: string,
  purposes: TokenPurposes,
) {
  const [body, signature] = token.split(".");

  if (!body || !signature || token.includes(".") === false || token.split(".").length !== 2)
    return yield* new TokenError({ message: "Malformed token", reason: "malformed" });

  const signatureBytes = yield* Effect.try({
    try: () => base64UrlToBytes(signature),
    catch: (cause) => new TokenError({ message: "Malformed token", reason: "malformed", cause }),
  });

  const key = yield* Effect.tryPromise({
    try: () =>
      crypto.subtle.importKey(
        "raw",
        new TextEncoder().encode(secret),
        { name: "HMAC", hash: "SHA-256" },
        false,
        ["verify"],
      ),
    catch: cryptoError,
  });

  const valid = yield* Effect.tryPromise({
    try: () => crypto.subtle.verify("HMAC", key, signatureBytes, new TextEncoder().encode(body)),
    catch: cryptoError,
  });

  if (!valid)
    return yield* new TokenError({
      message: "Invalid token signature",
      reason: "invalid_signature",
    });

  return yield* Effect.try({
    try: () =>
      Schema.decodeUnknownSync(schemaFor(purposes))(
        JSON.parse(new TextDecoder().decode(base64UrlToBytes(body))),
      ) as TokenPayload,
    catch: (cause) =>
      new TokenError({ message: "Invalid token payload", reason: "invalid_payload", cause }),
  });
});

/**
 * Verify a token against one purpose, or against a non-empty set of purposes
 * that share a callback. The returned payload is narrowed to the member(s)
 * selected, so reading a field another flow owns is a compile error.
 */
export function verifyToken<Purpose extends TokenPurpose>(
  secret: string,
  token: string,
  purpose: Purpose,
): Effect.Effect<TokenPayloadFor<Purpose>, TokenError>;
export function verifyToken<Purposes extends TokenPurposes>(
  secret: string,
  token: string,
  purposes: Purposes,
): Effect.Effect<TokenPayloadFor<Purposes[number]>, TokenError>;
export function verifyToken(
  secret: string,
  token: string,
  purpose: TokenPurpose | TokenPurposes,
): Effect.Effect<TokenPayload, TokenError> {
  const purposes: TokenPurposes = typeof purpose === "string" ? [purpose] : purpose;

  return verifyTokenImpl(secret, token, purposes);
}
