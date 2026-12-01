import { Cause, Deferred, Effect, Exit, Fiber } from "effect";
import { HttpClient, HttpClientResponse } from "effect/http";
import { TestClock } from "effect/testing";
import { describe, expect, it } from "vitest";
import { createHttpApi } from "./client.ts";

const origin = "https://mattrax.test";
const token = "mtx_test_token_123456";

describe("Mattrax HttpClient", () => {
  it("pages through a legacy collection until every row is read", async () => {
    const at = "2026-01-01T00:00:00.000Z";
    const group = (id: string, name: string) => ({
      id: `gr_${id.padEnd(20, "x")}`,
      name,
      kind: "manual",
      createdAt: at,
      updatedAt: at,
    });

    const requests: Array<Record<string, string>> = [];

    const client = HttpClient.make((request) =>
      Effect.sync(() => {
        // The test harness keeps query parameters on the request rather than
        // the URL; the production fetch client applies them.
        const params = Object.fromEntries(
          ((request as any).urlParams?.params ?? []) as ReadonlyArray<[string, string]>,
        ) as Record<string, string>;
        requests.push(params);

        const offset = Number(params.offset ?? 0);
        const rows =
          offset === 0 ? [group("1", "Alpha"), group("2", "Bravo")] : [group("3", "Charlie")];

        return HttpClientResponse.fromWeb(
          request,
          new Response(JSON.stringify({ rows, total: 3 }), {
            headers: { "content-type": "application/json" },
          }),
        );
      }),
    );

    const result = await Effect.runPromise(
      createHttpApi(client, origin, token).listGroups("tenant-1"),
    );

    expect(result.total).toBe(3);
    expect(result.rows.map((row) => row.name)).toEqual(["Alpha", "Bravo", "Charlie"]);
    expect(requests.map((params) => params.offset)).toEqual(["0", "2"]);
    expect(requests.every((params) => params.limit === "500")).toBe(true);
  });

  it("fails instead of returning a partial collection past the row ceiling", async () => {
    const at = "2026-01-01T00:00:00.000Z";
    const rows = Array.from({ length: 500 }, (_, index) => ({
      id: `gr_${String(index).padStart(20, "x")}`,
      name: `Group ${index}`,
      kind: "manual",
      createdAt: at,
      updatedAt: at,
    }));

    const client = HttpClient.make((request) =>
      Effect.sync(() =>
        HttpClientResponse.fromWeb(
          request,
          new Response(JSON.stringify({ rows, total: 20_000 }), {
            headers: { "content-type": "application/json" },
          }),
        ),
      ),
    );

    const failure = await Effect.runPromise(
      Effect.flip(createHttpApi(client, origin, token).listGroups("tenant-1")),
    );

    expect(failure.message).toContain("more than the 10000 a command reads");
  });

  it("sends authenticated requests and decodes responses", async () => {
    let authorization: string | undefined;
    let accept: string | undefined;
    const client = HttpClient.make((request) =>
      Effect.sync(() => {
        authorization = request.headers.authorization;
        accept = request.headers.accept;

        return HttpClientResponse.fromWeb(
          request,
          new Response(JSON.stringify({ tenants: [] }), {
            headers: { "content-type": "application/json" },
          }),
        );
      }),
    );

    expect(await Effect.runPromise(createHttpApi(client, origin, token).listTenants())).toEqual({
      tenants: [],
    });
    expect(authorization).toBe(`Bearer ${token}`);
    expect(accept).toBe("application/json");
  });

  it("renders OAuth error descriptions instead of dropping the envelope", async () => {
    const client = HttpClient.make((request) =>
      Effect.succeed(
        HttpClientResponse.fromWeb(
          request,
          new Response(
            JSON.stringify({
              error: "invalid_grant",
              error_description: "Invalid or expired authorization code",
            }),
            {
              status: 400,
              headers: { "content-type": "application/json" },
            },
          ),
        ),
      ),
    );

    const error = await Effect.runPromise(
      Effect.flip(createHttpApi(client, origin, token).listTenants()),
    );

    expect(error.message).toContain("HTTP 400 (invalid_grant)");
    expect(error.message).toContain("Invalid or expired authorization code");
  });

  it("falls back when envelope fields are empty or whitespace", async () => {
    const client = HttpClient.make((request) =>
      Effect.succeed(
        HttpClientResponse.fromWeb(
          request,
          new Response(
            JSON.stringify({ error: "invalid_grant", error_description: "   ", message: "" }),
            {
              status: 400,
              headers: { "content-type": "application/json" },
            },
          ),
        ),
      ),
    );

    const error = await Effect.runPromise(
      Effect.flip(createHttpApi(client, origin, token).listTenants()),
    );

    expect(error.message).toContain("HTTP 400 (invalid_grant)");
    expect(error.message).toContain("Request failed");
    // The tag is not repeated as the description.
    expect(error.message).not.toContain("(invalid_grant): invalid_grant");
  });

  it("summarises a non-JSON error body instead of echoing it", async () => {
    const client = HttpClient.make((request) =>
      Effect.succeed(
        HttpClientResponse.fromWeb(
          request,
          new Response("Error: connect failed password=hunter2 user@corp.test", {
            status: 500,
            headers: { "content-type": "text/plain" },
          }),
        ),
      ),
    );

    const error = await Effect.runPromise(
      Effect.flip(createHttpApi(client, origin, token).listTenants()),
    );

    expect(error.message).toContain("HTTP 500");
    expect(error.message).toContain("non-JSON error response");
    expect(error.message).not.toContain("hunter2");
    expect(error.message).not.toContain("user@corp.test");
  });

  it("redacts credentials echoed by a JSON error envelope", async () => {
    const client = HttpClient.make((request) =>
      Effect.succeed(
        HttpClientResponse.fromWeb(
          request,
          new Response(
            JSON.stringify({
              _tag: "Unauthorized",
              message: "Token mtx_abcdefghijkl rejected for Bearer abcdefghijklmnop",
            }),
            {
              status: 401,
              headers: { "content-type": "application/json" },
            },
          ),
        ),
      ),
    );

    const error = await Effect.runPromise(
      Effect.flip(createHttpApi(client, origin, token).listTenants()),
    );

    expect(error.message).not.toContain("mtx_abcdefghijkl");
    expect(error.message).not.toContain("abcdefghijklmnop");
    expect(error.message).toContain("mtx_…ijkl");
  });

  it("preserves API error details and request ids", async () => {
    const client = HttpClient.make((request) =>
      Effect.succeed(
        HttpClientResponse.fromWeb(
          request,
          new Response(JSON.stringify({ _tag: "Unauthorized", message: "Token rejected" }), {
            status: 401,
            headers: { "x-request-id": "request-1" },
          }),
        ),
      ),
    );

    const error = await Effect.runPromise(
      Effect.flip(createHttpApi(client, origin, token).listTenants()),
    );

    expect(error.message).toContain("HTTP 401 (Unauthorized): Token rejected");
    expect(error.message).toContain("[request request-1]");
  });

  it("encodes query parameters through HttpClientRequest", async () => {
    let requestedUrl: URL | undefined;
    const client = HttpClient.make((_request, url) =>
      Effect.sync(() => {
        requestedUrl = url;

        return HttpClientResponse.fromWeb(
          _request,
          new Response(JSON.stringify({ devices: [], total: 0 }), {
            headers: { "content-type": "application/json" },
          }),
        );
      }),
    );

    await Effect.runPromise(
      createHttpApi(client, origin, token).searchDevices("tenant/a", {
        q: "hello world",
        limit: 5,
        offset: 0,
      }),
    );

    expect(requestedUrl?.pathname).toBe("/api/v1/tenants/tenant%2Fa/devices/search");
    expect(requestedUrl?.searchParams.get("q")).toBe("hello world");
    expect(requestedUrl?.searchParams.get("limit")).toBe("5");
    expect(requestedUrl?.searchParams.has("status")).toBe(false);
  });

  it("aborts an in-flight request when the fiber is interrupted", async () => {
    const started = await Effect.runPromise(Deferred.make<void>());
    let signal: AbortSignal | undefined;
    const client = HttpClient.make((_request, _url, abortSignal) =>
      Effect.sync(() => {
        signal = abortSignal;
      }).pipe(Effect.andThen(Deferred.succeed(started, undefined)), Effect.andThen(Effect.never)),
    );
    const fiber = Effect.runFork(createHttpApi(client, origin, token).listTenants());

    await Effect.runPromise(Deferred.await(started));
    await Effect.runPromise(Fiber.interrupt(fiber));
    await Effect.runPromise(Fiber.await(fiber));

    expect(signal?.aborted).toBe(true);
  });

  it("cancels response body reads on interruption", async () => {
    let cancelled = false;
    let bodyStarted!: () => void;
    const bodyRead = new Promise<void>((resolve) => {
      bodyStarted = resolve;
    });
    const client = HttpClient.make((request) =>
      Effect.succeed(
        HttpClientResponse.fromWeb(
          request,
          new Response(
            new ReadableStream({
              start() {
                bodyStarted();
              },
              cancel() {
                cancelled = true;
              },
            }),
          ),
        ),
      ),
    );
    const fiber = Effect.runFork(createHttpApi(client, origin, token).listTenants());

    await bodyRead;
    await Effect.runPromise(Fiber.interrupt(fiber));
    await Effect.runPromise(Fiber.await(fiber));

    expect(cancelled).toBe(true);
  });

  it("times out requests that never receive a response", async () => {
    // Gate the clock on the transport actually starting: under CPU contention a
    // fork plus TestClock's own yield is not a reliable scheduling barrier, so
    // the 30s deadline may not be installed before virtual time is advanced.
    const started = Deferred.makeUnsafe<void>();
    const client = HttpClient.make(() =>
      Deferred.succeed(started, undefined).pipe(Effect.andThen(Effect.never)),
    );
    const error = await Effect.runPromise(
      Effect.gen(function* () {
        const fiber = yield* Effect.forkChild(createHttpApi(client, origin, token).listTenants());
        yield* Deferred.await(started);
        yield* TestClock.adjust("31 seconds");

        const exit = yield* Fiber.await(fiber);

        return Exit.isFailure(exit)
          ? Cause.squash(exit.cause)
          : yield* Effect.die("Expected timeout");
      }).pipe(Effect.provide(TestClock.layer())),
    );

    expect(error).toMatchObject({ message: expect.stringContaining("timed out after 30 seconds") });
  });
});
