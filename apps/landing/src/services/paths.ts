/** Paths of the hosted services. Kept dependency-free for the middleware. */
export const API_PREFIX = "/services/api";

/** The operator's vendor certificate renewal page. */
export const VENDOR_PAGE_PATH = "/services/vendor";
/** Public: the pending CSR, served from D1. */
export const VENDOR_CSR_PATH = "/services/vendor/csr";
/** Needs an upload token in the body. */
export const VENDOR_CERTIFICATE_PATH = "/services/vendor/certificate";

/** Services account pages. */
export const LOGIN_PAGE_PATH = "/services/login";
export const ACCOUNT_PAGE_PATH = "/services/account";

/** Browser endpoints for Services accounts. */
export const AUTH_START_PATH = `${API_PREFIX}/v1/auth/email/start`;
export const AUTH_VERIFY_PATH = `${API_PREFIX}/v1/auth/email/verify`;
export const AUTH_SESSION_PATH = `${API_PREFIX}/v1/auth/session`;
export const AUTH_LOGOUT_PATH = `${API_PREFIX}/v1/auth/logout`;
export const ACCOUNT_PATH = `${API_PREFIX}/v1/account`;

/**
 * Where to go after signing in: a `/services/` page on this origin, so the
 * login page cannot be used as an open redirect.
 */
export function servicesNextPath(next: string | null, origin: string): string {
  if (!next) return ACCOUNT_PAGE_PATH;
  try {
    const url = new URL(next, origin);
    if (url.origin === origin && url.pathname.startsWith("/services/") && !url.pathname.startsWith(`${API_PREFIX}/`)) {
      return `${url.pathname}${url.search}${url.hash}`;
    }
  } catch {}
  return ACCOUNT_PAGE_PATH;
}
