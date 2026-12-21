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
/** Where an admin approves a pending tenant link: `/services/authorize/<link id>`. */
export const AUTHORIZE_PAGE_PATH = "/services/authorize";
/** Stripe Checkout's success URL; activates the link and redirects to its page. */
export const CHECKOUT_RETURN_PATH = "/services/checkout/return";
/** Stripe sends billing events here. */
export const STRIPE_WEBHOOK_PATH = `${API_PREFIX}/v1/stripe/webhook`;
/** A tenant's page on mattrax.app. Servers link here, so it is not stored or returned. */
export const tenantPagePath = (linkId: string) => `${ACCOUNT_PAGE_PATH}/tenants/${linkId}`;

/** Browser endpoints for Services accounts. */
export const AUTH_START_PATH = `${API_PREFIX}/v1/auth/email/start`;
export const AUTH_VERIFY_PATH = `${API_PREFIX}/v1/auth/email/verify`;
export const AUTH_SESSION_PATH = `${API_PREFIX}/v1/auth/session`;
export const AUTH_LOGOUT_PATH = `${API_PREFIX}/v1/auth/logout`;
export const ACCOUNT_PATH = `${API_PREFIX}/v1/account`;
export const ACCOUNT_TENANTS_PATH = `${API_PREFIX}/v1/account/tenants`;
export const ACCOUNT_PORTAL_PATH = `${API_PREFIX}/v1/account/portal`;
export const TENANT_LINKS_PATH = `${API_PREFIX}/v1/tenant-links`;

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
  } catch {
    // Malformed URLs fall back to the account page.
  }
  return ACCOUNT_PAGE_PATH;
}
