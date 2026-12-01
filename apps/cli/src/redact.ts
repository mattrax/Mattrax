/**
 * Secrets the CLI may encounter in diagnostic messages, URLs or a
 * secret-bearing display field.
 *
 * Redaction belongs on diagnostic and explicitly safe display paths, not on
 * data documents such as a policy export. The last four characters are kept to
 * let an operator identify which credential was used without exposing enough
 * of it to reuse.
 */

const TOKEN = /mtx_[A-Za-z0-9_-]{6,}/gu;

/** Signed Windows tenant tokens are also embedded in discovery URLs. */
const WINDOWS_TENANT_TOKEN = /mttxw\d+\.[A-Za-z0-9._~+/=-]+/gu;

const BEARER_TOKEN = /\bBearer\s+([A-Za-z0-9._~+/=-]{8,})/giu;

/**
 * Query parameters whose values authenticate a request. Deliberately narrower
 * than names such as `code`, `key`, `sig` and `tenant`, which also occur in
 * ordinary URLs and must keep working in user data.
 */
const SECRET_QUERY_PARAMS = new Set([
  "access_token",
  "api_key",
  "apikey",
  "client_secret",
  "id_token",
  "password",
  "passphrase",
  "refresh_token",
  "secret",
  "signature",
  "token",
]);

/** `=` may appear percent-encoded when the URL is itself a query value. */
const QUERY_PARAMETER = /([?&])([A-Za-z0-9_.~-]+)(=|%3[dD])([^&#\s"'<>]*)/gu;

const secretSuffix = (value: string): string => (value.length > 8 ? `…${value.slice(-4)}` : "…");

/** Render a token without revealing enough of it to authenticate. */
export const redactToken = (token: string | undefined): string => {
  if (!token) return "(none)";

  const suffix = token.slice(-4);

  return token.startsWith("mtx_") ? `mtx_…${suffix}` : `…${suffix}`;
};

/**
 * Scrub credentials from diagnostic text, hints, URLs and formatted output.
 *
 * Covers API tokens, bearer headers, signed Windows tenant tokens and values of
 * common secret-bearing query parameters. Already-redacted values (starting
 * with `…`) are left alone so repeated passes keep the visible suffix.
 */
export const redactSecrets = (text: string): string =>
  text
    .replaceAll(TOKEN, redactToken)
    .replaceAll(WINDOWS_TENANT_TOKEN, (match) => {
      const separator = match.indexOf(".");
      const prefix = match.slice(0, separator + 1);
      const suffix = match.slice(-4);

      return `${prefix}…${suffix}`;
    })
    .replaceAll(BEARER_TOKEN, (_match, token: string) => `Bearer ${secretSuffix(token)}`)
    .replaceAll(
      QUERY_PARAMETER,
      (match, separator: string, key: string, assignment: string, value: string) =>
        value && !value.startsWith("…") && SECRET_QUERY_PARAMS.has(key.toLocaleLowerCase())
          ? `${separator}${key}${assignment}${secretSuffix(value)}`
          : match,
    );
