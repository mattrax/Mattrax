import { Clock, Effect } from "effect";
import { BadRequest, NotFound, ServiceUnavailable, TooManyRequests } from "./api";
import { Entropy } from "./platform";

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

/** Codes are typed in groups of four, in any case and with any separators. */
export function normaliseCode(value: string): string {
  return value.toUpperCase().replaceAll(/[^A-Z0-9]/g, "");
}

const LOOPBACK_HOSTS = new Set(["localhost", "127.0.0.1", "[::1]"]);

/**
 * A Mattrax server origin: `https://` on any host, or `http://` on loopback.
 * No path, query, fragment or credentials. Shared by server origins, the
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

export function decodeBase64(value: string): Uint8Array<ArrayBuffer> | null {
  try {
    const binary = atob(value);
    return Uint8Array.from(binary, (char) => char.charCodeAt(0));
  } catch {
    return null;
  }
}

export const invalidRequest = (message: string) => new BadRequest({ code: "invalid_request", message });
export const notFound = (message = "Not found.") => new NotFound({ code: "not_found", message });
export const tooManyRequests = (message: string) => new TooManyRequests({ code: "too_many_requests", message });
export const servicesUnavailable = (message = "Mattrax Cloud Services is having an issue, try again.") =>
  new ServiceUnavailable({ code: "services_unavailable", message });
