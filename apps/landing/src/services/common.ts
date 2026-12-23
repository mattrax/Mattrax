import { Clock, Effect } from "effect";
import { BadRequest, Conflict, Forbidden, NotFound, PaymentRequired, ServiceUnavailable, TooManyRequests } from "./api";
import { Entropy } from "./platform";
import { sha256HexBytes } from "./signing";

export const MINUTE = 60;
export const HOUR = 60 * MINUTE;
export const DAY = 24 * HOUR;

export const nowSeconds = Effect.map(Clock.currentTimeMillis, (millis) => Math.floor(millis / 1000));

export const randomBytes = (length: number) =>
  Effect.gen(function* () {
    const entropy = yield* Entropy;
    return entropy.bytes(length);
  });

const BASE32 = "ABCDEFGHJKLMNPQRSTUVWXYZ23456789";

export const randomBase32 = (length: number) =>
  Effect.map(randomBytes(length), (bytes) => Array.from(bytes, (byte) => BASE32[byte % BASE32.length]).join(""));

export const randomId = (prefix: string, bytes = 16) =>
  Effect.map(randomBytes(bytes), (data) => `${prefix}_${base64UrlBytes(data)}`);

const base64UrlBytes = (bytes: Uint8Array) => {
  let binary = "";
  for (const byte of bytes) binary += String.fromCharCode(byte);
  return btoa(binary).replaceAll("+", "-").replaceAll("/", "_").replace(/=+$/, "");
};

export const sha256Hex = (text: string) => Effect.promise(() => sha256HexBytes(new TextEncoder().encode(text)));

export const sha256HexOfBytes = (bytes: Uint8Array<ArrayBuffer>) => Effect.promise(() => sha256HexBytes(bytes));

/** Codes are typed in groups of four; the hash is of the normalised form. */
export function normaliseCode(value: string): string {
  return value.toUpperCase().replaceAll(/[^A-Z0-9]/g, "");
}

export const newCode = Effect.map(randomBase32(12), (code) => (code.match(/.{1,4}/g) ?? []).join("-"));

export const codeHash = (code: string) => sha256Hex(`code:${normaliseCode(code)}`);

const LOOPBACK_HOSTS = new Set(["localhost", "127.0.0.1", "[::1]"]);

/**
 * A Mattrax server origin: `https://` on any host, or `http://` on loopback.
 * No path, query, fragment or credentials. Shared by link origins, the
 * `mattrax-server` client discovery and redirect URIs.
 */
export function isServerOrigin(value: string): boolean {
  let url: URL;
  try {
    url = new URL(value);
  } catch {
    return false;
  }
  if (url.username || url.password || url.search || url.hash) return false;
  if (url.pathname !== "/" && url.pathname !== "") return false;
  if (url.origin !== value.replace(/\/$/, "")) return false;
  if (url.protocol === "https:") return url.host.length > 0;
  return url.protocol === "http:" && LOOPBACK_HOSTS.has(url.hostname);
}

export function normaliseOrigin(value: string): string | null {
  return isServerOrigin(value) ? new URL(value).origin : null;
}

export function normaliseTenantName(value: string): string | null {
  const trimmed = value.trim();
  return trimmed.length >= 1 && trimmed.length <= 64 && /^[\u0020-\u007e]+$/.test(trimmed) ? trimmed : null;
}

export function validTenantId(value: string): boolean {
  return /^[a-z0-9][a-z0-9-]{1,62}$/.test(value);
}

export function decodeBase64(value: string): Uint8Array<ArrayBuffer> | null {
  try {
    const binary = atob(value);
    return Uint8Array.from(binary, (char) => char.charCodeAt(0));
  } catch {
    return null;
  }
}

export function bytesEqual(a: Uint8Array, b: Uint8Array): boolean {
  if (a.length !== b.length) return false;
  let diff = 0;
  for (let index = 0; index < a.length; index++) diff |= a[index] ^ b[index];
  return diff === 0;
}

export const invalidRequest = (message: string) => new BadRequest({ code: "invalid_request", message });
export const forbidden = (message: string) => new Forbidden({ code: "forbidden", message });
export const notFound = (message = "Not found.") => new NotFound({ code: "not_found", message });
export const conflict = (code: string, message: string) => new Conflict({ code, message });
export const paymentRequired = (billingUrl: string | null) =>
  new PaymentRequired({
    code: "billing_required",
    message: "Billing for this organisation is not active.",
    billing_url: billingUrl,
  });
export const tooManyRequests = (message: string) => new TooManyRequests({ code: "too_many_requests", message });
export const servicesUnavailable = (message = "Mattrax Cloud Services is having an issue, try again.") =>
  new ServiceUnavailable({ code: "services_unavailable", message });
