import { describe, expect, it } from "vitest";
import { HttpRouter } from "effect/http";
import { createPostHogProxyRoutes, MAX_INGEST_BYTES } from "./ingest.ts";
import type { PostHogProxyConfig } from "./ingest.ts";

const makeHandler = (config: Partial<PostHogProxyConfig> = {}, fetchImpl?: typeof fetch) => {
  const requests: Array<{ url: string; init: RequestInit }> = [];
  const send: typeof fetch =
    fetchImpl ??
    (async (input, init) => {
      requests.push({ url: String(input), init: init ?? {} });
      return new Response(JSON.stringify({ status: 1 }), { status: 200 });
    });

  const handler = HttpRouter.toWebHandler(
    createPostHogProxyRoutes({
      enabled: true,
      apiKey: "phc_test",
      upstream: "https://posthog.example.com",
      fetch: send,
      ...config,
    }),
  ).handler;

  return { handler, requests };
};

const post = (
  handler: ReturnType<typeof makeHandler>["handler"],
  body: string,
  path = "/ingest/batch/",
) =>
  handler(
    new Request(`https://services.test${path}`, {
      method: "POST",
      headers: { "content-type": "application/json", "cf-connecting-ip": "203.0.113.9" },
      body,
    }),
  );

describe("PostHog ingestion proxy", () => {
  it("is disabled unless explicitly enabled", async () => {
    const { handler, requests } = makeHandler({ enabled: false });

    const response = await post(handler, JSON.stringify({ api_key: "phc_test", batch: [] }));

    expect(response.status).toBe(404);
    expect(requests).toHaveLength(0);
  });

  it("forwards only /batch/ without client headers or caller IP data", async () => {
    const { handler, requests } = makeHandler();
    const payload = {
      api_key: "phc_test",
      batch: [
        {
          event: "pageview",
          distinct_id: "user-1",
          properties: { $ip: "203.0.113.9", $geoip_disable: false, path: "/" },
        },
      ],
      extra: "dropped",
    };

    const response = await post(handler, JSON.stringify(payload));

    expect(response.status).toBe(200);
    expect(requests).toHaveLength(1);
    const [forwarded] = requests;
    expect(forwarded?.url).toBe("https://posthog.example.com/batch/");
    expect(forwarded?.init.method).toBe("POST");
    const headers = new Headers(forwarded?.init.headers);
    expect(headers.get("cf-connecting-ip")).toBeNull();
    expect(headers.get("cookie")).toBeNull();

    const body = JSON.parse(String(forwarded?.init.body)) as {
      api_key: string;
      extra?: string;
      batch: Array<{ properties: Record<string, string | boolean> }>;
    };

    expect(body.api_key).toBe("phc_test");
    expect(body.extra).toBeUndefined();
    expect(body.batch[0]?.properties).toMatchObject({ $geoip_disable: true, path: "/" });
    expect(body.batch[0]?.properties.$ip).toBeUndefined();
  });

  it("rejects a body over the size cap before forwarding", async () => {
    const { handler, requests } = makeHandler();
    const body = JSON.stringify({
      api_key: "phc_test",
      batch: [
        {
          event: "pageview",
          distinct_id: "user-1",
          properties: { blob: "x".repeat(MAX_INGEST_BYTES) },
        },
      ],
    });

    const response = await post(handler, body);

    expect(response.status).toBe(413);
    expect(requests).toHaveLength(0);
  });

  it("rejects a batch that is not the PostHog batch shape", async () => {
    const { handler, requests } = makeHandler();

    const response = await post(handler, JSON.stringify({ api_key: "phc_test", batch: "nope" }));

    expect(response.status).toBe(400);
    expect(requests).toHaveLength(0);
  });

  it("only serves the /ingest/batch/ path", async () => {
    const { handler } = makeHandler();

    const response = await post(
      handler,
      JSON.stringify({ api_key: "phc_test", batch: [] }),
      "/ingest/decide/",
    );

    expect(response.status).toBe(404);
  });

  it("rejects a batch for another PostHog project", async () => {
    const { handler, requests } = makeHandler();

    const response = await post(handler, JSON.stringify({ api_key: "phc_other", batch: [] }));

    expect(response.status).toBe(403);
    expect(requests).toHaveLength(0);
  });

  it("returns 404 for OPTIONS when the proxy is disabled", async () => {
    const { handler } = makeHandler({ enabled: false });

    const response = await handler(
      new Request("https://services.test/ingest/batch/", { method: "OPTIONS" }),
    );

    expect(response.status).toBe(404);
  });

  it("rejects a chunked body over the cap", async () => {
    const { handler, requests } = makeHandler();
    const body = new ReadableStream<Uint8Array>({
      start(controller) {
        controller.enqueue(new Uint8Array(MAX_INGEST_BYTES + 1));
        controller.close();
      },
    });

    const response = await handler(
      new Request("https://services.test/ingest/batch/", {
        method: "POST",
        body,
        duplex: "half",
      } as RequestInit),
    );

    expect(response.status).toBe(413);
    expect(requests).toHaveLength(0);
  });

  it("answers CORS preflight", async () => {
    const { handler } = makeHandler();

    const response = await handler(
      new Request("https://services.test/ingest/batch/", { method: "OPTIONS" }),
    );

    expect(response.status).toBe(204);
    expect(response.headers.get("access-control-allow-origin")).toBe("*");
    expect(response.headers.get("access-control-allow-methods")).toContain("POST");
  });

  it("forwards a 4xx from PostHog", async () => {
    const { handler } = makeHandler({}, async () => new Response("bad request", { status: 400 }));

    const response = await post(handler, JSON.stringify({ api_key: "phc_test", batch: [] }));

    expect(response.status).toBe(400);
  });

  it("returns 502 when the upstream is unavailable", async () => {
    const { handler } = makeHandler({}, async () => {
      throw new Error("network down");
    });

    const response = await post(handler, JSON.stringify({ api_key: "phc_test", batch: [] }));

    expect(response.status).toBe(502);
  });
});
