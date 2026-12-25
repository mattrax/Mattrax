import { decodePostHogPath, POSTHOG_PROXY_PREFIX } from "./posthog-path";

/** SDK files and remote config, served from PostHog's assets host. */
const isPostHogAsset = (path: string) =>
  path.startsWith("/static/") || path.startsWith("/array/");

export const isPostHogProxyPath = (pathname: string) =>
  pathname === POSTHOG_PROXY_PREFIX || pathname.startsWith(`${POSTHOG_PROXY_PREFIX}/`);

const notFound = () =>
  new Response(null, { status: 404, headers: { "Cache-Control": "no-store" } });

export async function handlePostHog(request: Request): Promise<Response> {
  const requestUrl = new URL(request.url);
  const rest = requestUrl.pathname.slice(POSTHOG_PROXY_PREFIX.length).replace(/^\//, "");
  const path = decodePostHogPath(rest);
  if (path === "/" || path.startsWith("//")) return notFound();
  const asset = isPostHogAsset(path);
  // Static assets and the array endpoint live on the assets host. The rest of
  // the ingestion and API traffic goes to the ingestion host.
  const hostname = asset ? "us-assets.i.posthog.com" : "us.i.posthog.com";

  const url = new URL(`https://${hostname}${path}${requestUrl.search}`);
  if (url.protocol !== "https:" || url.hostname !== hostname) return notFound();

  const headers = new Headers(request.headers);
  headers.set("Accept-Encoding", "");
  headers.set("host", hostname);

  const init: RequestInit & { duplex?: "half" } = {
    method: request.method,
    headers,
    body: request.body,
  };
  if (request.body) init.duplex = "half";

  const response = await fetch(url, init);
  const responseHeaders = new Headers(response.headers);
  // PostHog's SDK files are versioned and sent as immutable, so browsers can
  // keep them instead of fetching them through the Worker on every page view.
  // Ingestion, flags and survey responses must never be cached.
  if (!asset) responseHeaders.set("Cache-Control", "no-store");
  return new Response(response.body, {
    status: response.status,
    statusText: response.statusText,
    headers: responseHeaders,
  });
}
