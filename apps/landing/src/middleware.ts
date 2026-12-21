import type { StartMiddleware } from "@solidjs/vite-plugin";
import { handlePostHog, isPostHogProxyPath } from "~/lib/posthog-proxy";
import { API_PREFIX, CHECKOUT_RETURN_PATH, VENDOR_CERTIFICATE_PATH, VENDOR_CSR_PATH } from "~/services/paths";

const LEGACY_LEGAL_REDIRECTS: Record<string, string> = {
  "/privacy": "/legal/privacy",
  "/terms": "/legal/terms",
  "/security": "/legal/security",
};

const middleware: StartMiddleware = async (event, next) => {
  const request = event.request;
  const url = new URL(request.url);
  const pathname = url.pathname.length > 1 ? url.pathname.replace(/\/+$/, "") : url.pathname;
  const legalRedirect = LEGACY_LEGAL_REDIRECTS[pathname];
  if (legalRedirect) {
    const target = new URL(legalRedirect, url);
    target.search = url.search;
    return Response.redirect(target, 301);
  }
  if (isPostHogProxyPath(url.pathname)) return await handlePostHog(request);
  if (
    url.pathname === API_PREFIX ||
    url.pathname.startsWith(`${API_PREFIX}/`) ||
    url.pathname === VENDOR_CSR_PATH ||
    url.pathname === VENDOR_CERTIFICATE_PATH ||
    url.pathname === CHECKOUT_RETURN_PATH
  ) {
    const { handleServicesApi } = await import("~/services/worker");
    return await handleServicesApi(request);
  }

  const response = await next();
  // Service pages handle tokens and account state: keep them out of
  // referrers, caches and frames.
  if (!url.pathname.startsWith("/services/")) return response;
  const headers = new Headers(response.headers);
  headers.set("cache-control", "no-store");
  headers.set("referrer-policy", "no-referrer");
  headers.set("x-frame-options", "DENY");
  headers.set("content-security-policy", "frame-ancestors 'none'");
  return new Response(response.body, { status: response.status, statusText: response.statusText, headers });
};

export default middleware;
