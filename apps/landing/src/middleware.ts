import type { StartMiddleware } from "@solidjs/vite-plugin";
import { handlePostHog, POSTHOG_PROXY_PREFIX } from "~/lib/posthog-proxy";

const middleware: StartMiddleware = async (event, next) => {
  const request = event.request;
  const url = new URL(request.url);
  if (
    url.pathname === POSTHOG_PROXY_PREFIX ||
    url.pathname.startsWith(`${POSTHOG_PROXY_PREFIX}/`)
  ) {
    const rest = url.pathname.slice(POSTHOG_PROXY_PREFIX.length).replace(/^\//, "");
    const response = await handlePostHog(request, rest);
    const headers = new Headers(response.headers);
    headers.set("Cache-Control", "no-store");
    return new Response(response.body, {
      status: response.status,
      statusText: response.statusText,
      headers,
    });
  }

  return next();
};

export default middleware;
