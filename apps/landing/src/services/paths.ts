/** Paths of the hosted services. Kept dependency-free for the middleware. */
export const API_PREFIX = "/services/api";
export const AUTH_PREFIX = "/services/auth";

/** The operator's vendor certificate renewal page. */
export const VENDOR_PAGE_PATH = "/services/vendor";
/** Public: the pending CSR, served from D1. */
export const VENDOR_CSR_PATH = "/services/vendor/csr";
/** Needs an upload token in the body. */
export const VENDOR_CERTIFICATE_PATH = "/services/vendor/certificate";

/** Stripe sends billing events here, through Better Auth's Stripe plugin. */
export const STRIPE_WEBHOOK_PATH = `${AUTH_PREFIX}/stripe/webhook`;

/** Stripe Checkout's return page for the legacy flow. Read by the middleware. */
export const CHECKOUT_RETURN_PATH = "/services/checkout/return";

export const LOGIN_PAGE_PATH = "/services/login";
export const ACCOUNT_PAGE_PATH = "/services/account";
export const LINK_PAGE_PATH = "/services/link";
/** Kept as the name the backend's approval redirects use. */
export const AUTHORIZE_PAGE_PATH = LINK_PAGE_PATH;
export const CONSENT_PAGE_PATH = "/services/consent";
export const DEVICE_PAGE_PATH = "/services/device";
export const TENANT_GRANT_PAGE_PATH = "/services/tenant-grant";
export const ID_TOKEN_PATH = `${API_PREFIX}/id-token`;
export const TENANT_GRANTS_PATH = `${API_PREFIX}/tenant-grants`;

export const orgPagePath = (org: string) => `/services/o/${encodeURIComponent(org)}`;
export const membersPagePath = (org: string) => `${orgPagePath(org)}/members`;
export const billingPagePath = (org: string) => `${orgPagePath(org)}/billing`;
export const settingsPagePath = (org: string) => `${orgPagePath(org)}/settings`;
export const serverPagePath = (org: string, link: string) => `${orgPagePath(org)}/servers/${encodeURIComponent(link)}`;
export const invitationPagePath = (id: string) => `/services/invitations/${encodeURIComponent(id)}`;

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
