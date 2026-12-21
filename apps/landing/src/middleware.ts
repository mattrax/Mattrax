import type { StartMiddleware } from "@solidjs/vite-plugin";
import { handlePostHog, isPostHogAsset, POSTHOG_PROXY_PREFIX } from "~/lib/posthog-proxy";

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
  if (
    url.pathname === POSTHOG_PROXY_PREFIX ||
    url.pathname.startsWith(`${POSTHOG_PROXY_PREFIX}/`)
  ) {
    const rest = url.pathname.slice(POSTHOG_PROXY_PREFIX.length).replace(/^\//, "");
    const response = await handlePostHog(request, rest);
    const headers = new Headers(response.headers);
    // PostHog's SDK files are versioned and sent as immutable, so browsers
    // can keep them instead of fetching them through the Worker on every
    // page view. Ingestion, flags and survey responses must never be cached.
    if (!isPostHogAsset(rest)) headers.set("Cache-Control", "no-store");
    return new Response(response.body, {
      status: response.status,
      statusText: response.statusText,
      headers,
    });
  }

  return next();
};

export default middleware;
