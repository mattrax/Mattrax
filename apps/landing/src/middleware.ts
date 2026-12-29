import type { StartMiddleware } from "@solidjs/vite-plugin";
import { handlePostHog, isPostHogProxyPath } from "~/analytics/posthog-proxy";
import { API_PREFIX, VENDOR_CERTIFICATE_PATH, VENDOR_CSR_PATH } from "~/services/core/paths";

const isServicesApiPath = (pathname: string) =>
  pathname === API_PREFIX ||
  pathname.startsWith(`${API_PREFIX}/`) ||
  pathname.startsWith("/services/auth/") ||
  pathname === "/.well-known/openid-configuration" ||
  pathname === VENDOR_CSR_PATH ||
  pathname === VENDOR_CERTIFICATE_PATH;

const isServicesPage = (pathname: string) => pathname === "/services" || pathname.startsWith("/services/");

const middleware: StartMiddleware = async (event, next) => {
  const request = event.request;
  const { pathname } = new URL(request.url);

  if (isPostHogProxyPath(pathname)) return await handlePostHog(request);
  if (isServicesApiPath(pathname)) {
    const { handleServicesApi } = await import("~/services/edge/worker");
    return await handleServicesApi(request);
  }

  const response = await next();
  // Service pages handle tokens and account state: keep them out of
  // referrers, caches and frames.
  if (!isServicesPage(pathname)) return response;
  const headers = new Headers(response.headers);
  headers.set("cache-control", "no-store");
  headers.set("referrer-policy", "no-referrer");
  headers.set("x-frame-options", "DENY");
  headers.set("content-security-policy", "frame-ancestors 'none'");
  return new Response(response.body, { status: response.status, statusText: response.statusText, headers });
};

export default middleware;
