/** Errors, codes and small helpers shared by tenant links, billing and the signed tenant API. */
import { Clock, Effect } from "effect";
import { HttpServerRequest } from "effect/http";
import {
  BadRequest,
  Conflict,
  Forbidden,
  NotFound,
  PaymentRequired,
  ServiceUnavailable,
  TooManyRequests,
  Unauthorized,
} from "./api";
import { ipPrefix, setRetryAfter } from "./accounts";
import { base64ToBytes } from "./apple";
import { ML_DSA_65_PUBLIC_KEY_BYTES } from "./signing";
import { randomToken, sha256Hex } from "./vendor";

export const MINUTE = 60;
export const HOUR = 60 * MINUTE;
export const DAY = 24 * HOUR;

export const nowSeconds = Effect.map(Clock.currentTimeMillis, (millis) => Math.floor(millis / 1000));
export const hash = (data: string) => Effect.promise(() => sha256Hex(data));
export const newId = (prefix: string) => `${prefix}_${randomToken(16)}`;

export const linkNotFound = () =>
  new NotFound({ code: "link_not_found", message: "This tenant link does not exist, was denied or has expired." });
export const linkRevoked = () =>
  new Forbidden({ code: "link_revoked", message: "This tenant link was revoked. Unlink the tenant and link it again." });
export const linkNotActive = () =>
  new Forbidden({ code: "link_not_active", message: "This tenant link is waiting for approval and payment details." });
export const linkKeyReplaced = () =>
  new Forbidden({ code: "link_key_replaced", message: "Another server now holds this tenant link." });
export const signatureInvalid = (message = "The request signature is missing or invalid.") =>
  new Unauthorized({ code: "signature_invalid", message });
export const codeInvalid = (message = "That code is wrong, expired or already used.") =>
  new Forbidden({ code: "code_invalid", message });
export const forbidden = (message: string) => new Forbidden({ code: "forbidden", message });
export const invalidRequest = (message: string) => new BadRequest({ code: "invalid_request", message });
export const servicesUnavailable = (message = "Mattrax Services is unavailable. Try again later.") =>
  new ServiceUnavailable({ code: "services_unavailable", message });
export const billingRequired = () =>
  new PaymentRequired({
    code: "billing_required",
    message: "This tenant has no active Mattrax Services subscription. Fix billing on its page on mattrax.app.",
  });
export const conflict = (code: string, message: string) => new Conflict({ code, message });

export const rateLimited = (seconds: number, message: string) =>
  setRetryAfter(seconds).pipe(Effect.andThen(Effect.fail(new TooManyRequests({ code: "rate_limited", message }))));

export const requestIpPrefix = Effect.gen(function* () {
  const request = yield* HttpServerRequest.HttpServerRequest;
  return ipPrefix(request.headers["cf-connecting-ip"]);
});

/** Crockford base32: no I, L, O or U, so codes survive being read aloud or retyped. */
const ALPHABET = "0123456789ABCDEFGHJKMNPQRSTVWXYZ";

function randomBase32(length: number): string {
  // 256 is a multiple of 32, so masking keeps every character equally likely.
  return Array.from(crypto.getRandomValues(new Uint8Array(length)), (byte) => ALPHABET[byte & 31]).join("");
}

/** Uppercase, drop separators and fold look-alikes, so `abcd-efgh` and `ABCDEFGH` match. */
export function normaliseCode(value: string): string {
  return value
    .toUpperCase()
    .replaceAll(/[\s-]+/g, "")
    .replaceAll('O', "0")
    .replaceAll(/[IL]/g, "1");
}

const groups = (code: string, size: number) => code.match(new RegExp(`.{1,${size}}`, "g"))?.join("-") ?? "";

/** 8 characters (40 bits); a pending link dies after 5 wrong guesses. */
export const newUserCode = () => groups(randomBase32(8), 4);
/** 28 characters (140 bits): too many to guess, so no attempt counter. */
export const newRekeyCode = () => groups(randomBase32(28), 4);
export const codeHash = (linkId: string, code: string) => hash(`${linkId}:${normaliseCode(code)}`);

export function decodePublicKey(value: string): Uint8Array<ArrayBuffer> | null {
  try {
    const bytes = base64ToBytes(value.replaceAll(/\s+/g, ""));
    return bytes.length === ML_DSA_65_PUBLIC_KEY_BYTES ? bytes : null;
  } catch {
    return null;
  }
}

export const publicKeyFrom = (value: string) => {
  const key = decodePublicKey(value);
  return key
    ? Effect.succeed(key)
    : Effect.fail(invalidRequest("public_key must be base64 of a raw 1952-byte ML-DSA-65 public key."));
};

export function bytesEqual(a: Uint8Array, b: Uint8Array): boolean {
  return a.length === b.length && a.every((byte, index) => byte === b[index]);
}

/** An http(s) origin with nothing after it but an optional slash. */
export function normaliseOrigin(value: string): string | null {
  try {
    const url = new URL(value.trim());
    if (url.protocol !== "https:" && url.protocol !== "http:") return null;
    if (url.username || url.password || url.search || url.hash || (url.pathname !== "/" && url.pathname !== "")) return null;
    return url.origin;
  } catch {
    return null;
  }
}

/** 1-64 printable characters, with no control or invisible formatting characters. */
export function normaliseTenantName(value: string): string | null {
  const name = value.trim();
  const length = Array.from(name).length;
  return length >= 1 && length <= 64 && !/[\p{Cc}\p{Cf}\p{Zl}\p{Zp}]/u.test(name) ? name : null;
}

export function validLocalTenantId(value: string): boolean {
  return /^[\u0021-\u007e]{1,128}$/.test(value);
}

/** Deliberately loose: the email proves the address works. */
export function normaliseEmail(value: string): string | null {
  const email = value.trim().toLowerCase();
  return email.length <= 254 && /^[^\s@]+@[^\s@]+\.[^\s@]+$/.test(email) ? email : null;
}