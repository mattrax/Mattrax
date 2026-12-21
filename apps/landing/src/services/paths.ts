/** Paths of the hosted services. Kept dependency-free for the middleware. */
export const API_PREFIX = "/services/api";

/** The operator's vendor certificate renewal page. */
export const VENDOR_PAGE_PATH = "/services/vendor";
/** Public: the pending CSR, served from D1. */
export const VENDOR_CSR_PATH = "/services/vendor/csr";
/** Needs an upload token in the body. */
export const VENDOR_CERTIFICATE_PATH = "/services/vendor/certificate";
