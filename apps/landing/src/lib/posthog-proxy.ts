// This endpoint proxies requests to PostHog's API.
// It has a random name to make blocking less likely.

export const POSTHOG_PROXY_PREFIX = "/ph_4DkU";

/** SDK files and remote config, served from PostHog's assets host. */
export const isPostHogAsset = (rest: string) =>
  rest.startsWith("static/") || rest.startsWith("array/");

export async function handlePostHog(request: Request, rest: string): Promise<Response> {
  const requestUrl = new URL(request.url);
  // Static assets and the array endpoint live on the assets host. The rest of
  // the ingestion and API traffic goes to the ingestion host.
  const hostname = isPostHogAsset(rest) ? "us-assets.i.posthog.com" : "us.i.posthog.com";

  const url = new URL(requestUrl);
  url.protocol = "https:";
  url.hostname = hostname;
  url.port = "443";
  url.pathname = `/${rest}`;

  const headers = new Headers(request.headers);
  headers.set("Accept-Encoding", "");
  headers.set("host", hostname);

  const init: RequestInit & { duplex?: "half" } = {
    method: request.method,
    headers,
    body: request.body,
  };
  if (request.body) init.duplex = "half";

  return await fetch(url.toString(), init);
}
