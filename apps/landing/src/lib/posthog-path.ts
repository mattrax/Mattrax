// Shared by the browser SDK config and the Worker proxy.
//
// Generic filter-list rules such as EasyPrivacy's `/i/v0/e/*` match PostHog's
// endpoint paths on any domain, so a first-party proxy prefix alone is not
// enough. The SDK sends each request to the proxy prefix followed by its
// canonical PostHog path encoded as one base64url segment, and the proxy
// decodes it before forwarding.

// Random name to make blocking less likely.
export const POSTHOG_PROXY_PREFIX = "/ph_4DkU";

export function encodePostHogPath(path: string): string {
  return btoa(path).replaceAll('+', "-").replaceAll('/', "_").replace(/=+$/, "");
}

/**
 * Returns the canonical PostHog path for the part of a proxy URL after the
 * prefix. Unencoded paths are passed through so pages cached from before the
 * paths were encoded keep working.
 */
export function decodePostHogPath(rest: string): string {
  if (/^[A-Za-z0-9_-]+$/.test(rest)) {
    try {
      const decoded = atob(rest.replaceAll('-', "+").replaceAll('_', "/"));
      if (decoded.startsWith("/")) return decoded;
    } catch {
      // Not base64url; treat it as a plain path.
    }
  }
  return `/${rest}`;
}
