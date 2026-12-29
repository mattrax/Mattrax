import { describe, expect, it } from "vite-plus/test";
import { encodePostHogPath, POSTHOG_PROXY_PREFIX } from "./posthog-path";
import { handlePostHog } from "./posthog-proxy";

const captureFetch = async <T>(
  respond: (url: URL) => Response,
  run: () => Promise<T>,
): Promise<{ result: T; urls: string[] }> => {
  const original = globalThis.fetch;
  const urls: string[] = [];
  globalThis.fetch = (async (input: RequestInfo | URL) => {
    const url = input instanceof Request ? input.url : input.toString();
    urls.push(url);
    return respond(new URL(url));
  });
  try {
    return { result: await run(), urls };
  } finally {
    globalThis.fetch = original;
  }
};

describe("PostHog proxy", () => {
  it("forwards encoded ingestion paths to PostHog without caching", async () => {
    const { result, urls } = await captureFetch(
      () => new Response("ok", { status: 200, headers: { "cache-control": "public, max-age=60" } }),
      () =>
        handlePostHog(
          new Request(`https://mattrax.app${POSTHOG_PROXY_PREFIX}/${encodePostHogPath("/e/")}?ip=1`, {
            method: "POST",
            body: "{}",
          }),
        ),
    );
    expect(urls).toEqual(["https://us.i.posthog.com/e/?ip=1"]);
    expect(result.status).toBe(200);
    expect(result.headers.get("cache-control")).toBe("no-store");
  });

  it("keeps upstream cache headers for PostHog SDK assets", async () => {
    const { result, urls } = await captureFetch(
      () => new Response("script", { status: 200, headers: { "cache-control": "public, max-age=31536000, immutable" } }),
      () =>
        handlePostHog(
          new Request(`https://mattrax.app${POSTHOG_PROXY_PREFIX}/${encodePostHogPath("/static/array.js")}`),
        ),
    );
    expect(urls).toEqual(["https://us-assets.i.posthog.com/static/array.js"]);
    expect(result.status).toBe(200);
    expect(result.headers.get("cache-control")).toBe("public, max-age=31536000, immutable");
  });

  it("still forwards unencoded paths from pages cached before path encoding", async () => {
    const { urls } = await captureFetch(
      () => new Response("ok"),
      () => handlePostHog(new Request(`https://mattrax.app${POSTHOG_PROXY_PREFIX}/decide/?v=3`)),
    );
    expect(urls).toEqual(["https://us.i.posthog.com/decide/?v=3"]);
  });

  it("rejects empty and protocol-relative paths without calling PostHog", async () => {
    for (const pathname of [
      POSTHOG_PROXY_PREFIX,
      `${POSTHOG_PROXY_PREFIX}/`,
      `${POSTHOG_PROXY_PREFIX}${encodePostHogPath("//evil.example/capture")}`,
      `${POSTHOG_PROXY_PREFIX}//evil.example/capture`,
    ]) {
      const { result, urls } = await captureFetch(
        () => new Response("unexpected"),
        () => handlePostHog(new Request(`https://mattrax.app${pathname}`)),
      );
      expect(urls).toEqual([]);
      expect(result.status).toBe(404);
      expect(result.headers.get("cache-control")).toBe("no-store");
    }
  });
});
