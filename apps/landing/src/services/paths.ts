/** Paths of the hosted services. Kept dependency-free for the middleware. */
export const API_PREFIX = "/services/api";
export const AUTH_PREFIX = "/services/auth";

/** The operator's vendor certificate renewal page. */
export const VENDOR_PAGE_PATH = "/services/vendor";
/** Public: the pending CSR, served from D1. */
export const VENDOR_CSR_PATH = "/services/vendor/csr";
/** Needs an upload token in the body. */
export const VENDOR_CERTIFICATE_PATH = "/services/vendor/certificate";

/** Stripe sends subscription events here. */
export const STRIPE_WEBHOOK_PATH = `${API_PREFIX}/stripe/webhook`;

export const LOGIN_PAGE_PATH = "/services/login";
export const ACCOUNT_PAGE_PATH = "/services/account";
export const CLAIM_PAGE_PATH = "/services/claim";
export const CONSENT_PAGE_PATH = "/services/consent";
export const DEVICE_PAGE_PATH = "/services/device";
export const TENANT_GRANT_PAGE_PATH = "/services/tenant-grant";
export const ID_TOKEN_PATH = `${API_PREFIX}/id-token`;
export const TENANT_GRANTS_PATH = `${API_PREFIX}/tenant-grants`;
export const CLAIM_PATH = `${API_PREFIX}/claim`;
export const MY_TENANTS_PATH = `${API_PREFIX}/me/tenants`;
export const TENANTS_PATH = `${API_PREFIX}/tenants`;
export const HEALTH_PATH = `${API_PREFIX}/v1/health`;
export const CONNECT_PATH = "/services/connect";

export const tenantBillingPath = (server: string, tenant: string) => `${TENANTS_PATH}/${encodeURIComponent(server)}/${encodeURIComponent(tenant)}/billing`;

export const tenantPagePath = (server: string, tenant: string) => `/services/t/${encodeURIComponent(server)}/${encodeURIComponent(tenant)}`;

/**
 * Where to go after signing in: a `/services/` page on this origin, so the
 * login page cannot be used as an open redirect.
 */
export function servicesNextPath(next: string | null, origin: string, fallback = "/services"): string {
  if (!next) return fallback;
  try {
    const url = new URL(next, origin);
    if (url.origin === origin && url.pathname.startsWith("/services/") && !url.pathname.startsWith(`${API_PREFIX}/`) && !url.pathname.startsWith(`${AUTH_PREFIX}/`)) {
      return `${url.pathname}${url.search}${url.hash}`;
    }
  } catch {
    // Malformed URLs fall back.
  }
  return fallback;
}
