/** The Mattrax Cloud origin. Its links are hosted and shown by name. */
export const MATTRAX_CLOUD_ORIGIN = "https://manage.mattrax.app";

const LOOPBACK_HOSTS = new Set(["localhost", "127.0.0.1", "[::1]"]);

/**
 * A bare server origin: `https://` on any host, or `http://` on loopback. No
 * path, query, fragment or credentials. The server applies the same rule.
 */
export function isServerOrigin(value: string): boolean {
  let url: URL;
  try {
    url = new URL(value);
  } catch {
    return false;
  }
  if (url.username || url.password) return false;
  if (value !== url.origin && value !== `${url.origin}/`) return false;
  if (url.protocol === "https:") return true;
  return url.protocol === "http:" && LOOPBACK_HOSTS.has(url.hostname);
}

export const hostOf = (origin: string) => {
  try {
    return new URL(origin).host;
  } catch {
    return origin;
  }
};

export const originOf = (url: string) => {
  try {
    return new URL(url).origin;
  } catch {
    return "";
  }
};

/** A server key ID shortened for display: `sha256:` and its first 12 hex digits. */
export const shortKey = (keyId: string) => keyId.slice(0, "sha256:".length + 12);
