/**
 * Redaction for APNs diagnostics.
 *
 * Transports attach the upstream HTTP body to their error messages, which can
 * contain vendor HTML, addresses, push identifiers or credentials. Those
 * messages surface as device error text in the admin UI/CLI and in the APNs
 * relay response, so they are scrubbed before being stored or returned.
 *
 * The rules mirror the Apple Business Manager redaction: remove known secret
 * shapes, collapse whitespace and bound the result.
 */

const EMAIL = /[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,}/g;

const JWT = /\beyJ[A-Za-z0-9_-]*\.[A-Za-z0-9_-]+\.[A-Za-z0-9_-]+(?=$|[^A-Za-z0-9_-])/g;

const BEARER = /\bBearer\s+[A-Za-z0-9._~+/=-]+/gi;

const SECRET_NAME =
  "token|secret|password|signature|authorization|certificate|private_key|cert_pem|privatekeypem|client_assertion";

/** Query-string style assignments, including a percent-encoded equals sign. */
const ASSIGNMENT_EQUALS =
  new RegExp(`(["']?(?:${SECRET_NAME})["']?\\s*(?:=|%3D)\\s*["']?)[^&\\s,;"']+`, "gi");

/** JSON/header style assignments, redacted to the end of the value. */
const ASSIGNMENT_COLON =
  new RegExp(`(["']?(?:${SECRET_NAME})["']?\\s*:\\s*["']?)[^,;&\\n"']+`, "gi");

/**
 * Complete PEM blocks, plus a truncated block (a body cut off mid-key). The
 * truncated form runs to the end so no key material can survive the bound.
 */
const PEM = /-----BEGIN [A-Z ]+-----[\s\S]*?(?:-----END [A-Z ]+-----|$)/g;

/**
 * Cap before running the regexes. Upstream error pages can be large, and the
 * redactor only ever returns a device-sized message anyway.
 */
const MAX_REDACTION_INPUT = 8_192;

/** Replace control characters without a regex that matches them literally. */
const withoutControlCharacters = (value: string) =>
  Array.from(value, (character) => {
    const code = character.charCodeAt(0);

    return code < 0x20 || code === 0x7f ? " " : character;
  }).join("");

const asText = (cause: unknown): string => {
  if (cause instanceof Error) return cause.message;
  if (typeof cause === "string") return cause;

  try {
    return JSON.stringify(cause) ?? "";
  } catch {
    return String(cause);
  }
};

/**
 * Redact, collapse and bound a diagnostic string. Returns `""` for empty
 * input so callers can supply their own stable fallback.
 */
export const redactApnsDiagnostics = (value: string, limit = 255): string => {
  const redacted = withoutControlCharacters(
    value
      .slice(0, MAX_REDACTION_INPUT)
      .replaceAll(PEM, "[pem]")
      .replaceAll(EMAIL, "[email]")
      .replaceAll(JWT, "[token]")
      .replaceAll(BEARER, "Bearer [token]")
      .replaceAll(ASSIGNMENT_COLON, "$1[redacted]")
      .replaceAll(ASSIGNMENT_EQUALS, "$1[redacted]"),
  )
    .replaceAll(/\s+/g, " ")
    .trim();

  return redacted.slice(0, limit);
};

/**
 * Describe a transport failure without leaking upstream diagnostics.
 *
 * Accepts an `Error`, a string or any JSON-serialisable value. When nothing
 * remains after redaction the caller's stable fallback is returned.
 */
export const describeApnsFailure = (
  cause: unknown,
  fallback: string,
  limit = 255,
): string => redactApnsDiagnostics(asText(cause), limit) || fallback;
