import { Effect, Fiber } from "effect";
import { describe, expect, it } from "vitest";
import { FederatedTokenError, makeFederatedTokenVerifier } from "./federated.js";

const NOW = Date.parse("2026-11-01T00:00:00Z");
const tenantId = "11111111-1111-1111-1111-111111111111";
const audience = "22222222-2222-2222-2222-222222222222";

const encode = (value: unknown) =>
  Buffer.from(JSON.stringify(value), "utf8").toString("base64url");

const token = `${encode({ alg: "RS256", typ: "JWT", kid: "test-key" })}` + "." +
  `${encode({
    iss: `https://login.microsoftonline.com/${tenantId}/v2.0`,
    aud: audience,
    tid: tenantId,
    sub: "subject-1",
    exp: Math.floor(NOW / 1000) + 3600,
  })}` + ".c2lnbmF0dXJl";

const validate = (
  fetchImpl: typeof globalThis.fetch,
  overrides: { readonly jwksTimeoutMs?: number } = {},
) =>
  makeFederatedTokenVerifier().validate({
    token,
    tenantId,
    audience,
    jwksUri: "https://login.example.test/jwks",
    fetch: fetchImpl,
    now: NOW,
    ...overrides,
  });

describe("federated JWKS fetch", () => {
  it("reports a timeout as a typed JWKS failure without retrying it", async () => {
    let calls = 0;
    const startedAt = Date.now();
    const fetchImpl: typeof globalThis.fetch = (_input, init) => {
      calls += 1;

      return new Promise<Response>((_resolve, reject) => {
        init?.signal?.addEventListener("abort", () =>
          reject(new DOMException("aborted", "AbortError")),
        );
      });
    };

    const error = await Effect.runPromise(
      Effect.flip(validate(fetchImpl, { jwksTimeoutMs: 10 })),
    );

    expect(error).toBeInstanceOf(FederatedTokenError);
    expect(error).toMatchObject({
      _tag: "FederatedTokenError",
      reason: "jwks",
      jwksFailure: "timeout",
    });
    expect(error.message).toContain("timed out");
    // Retrying a black-holed endpoint would multiply the caller's deadline.
    expect(calls).toBe(1);
    expect(Date.now() - startedAt).toBeLessThan(1_000);
  });

  it("retries transient HTTP failures a bounded number of times", async () => {
    let calls = 0;
    const fetchImpl: typeof globalThis.fetch = async () => {
      calls += 1;

      return new Response("", { status: 503 });
    };

    const error = await Effect.runPromise(Effect.flip(validate(fetchImpl)));

    expect(error).toMatchObject({
      reason: "jwks",
      jwksFailure: "http",
      status: 503,
    });
    expect(calls).toBe(3);
  });

  it("does not retry a non-transient HTTP failure", async () => {
    let calls = 0;
    const fetchImpl: typeof globalThis.fetch = async () => {
      calls += 1;

      return new Response("denied", { status: 403 });
    };

    const error = await Effect.runPromise(Effect.flip(validate(fetchImpl)));

    expect(error).toMatchObject({
      reason: "jwks",
      jwksFailure: "http",
      status: 403,
    });
    expect(calls).toBe(1);
  });

  it("maps an oversized response to a typed failure without retrying", async () => {
    let calls = 0;
    const fetchImpl: typeof globalThis.fetch = async () => {
      calls += 1;

      return new Response("{}", {
        status: 200,
        headers: { "content-length": String(128 * 1024 * 4) },
      });
    };

    const error = await Effect.runPromise(Effect.flip(validate(fetchImpl)));

    expect(error).toMatchObject({
      reason: "jwks",
      jwksFailure: "too_large",
    });
    expect(calls).toBe(1);
  });

  it("aborts the request when the caller is interrupted", async () => {
    let aborted = false;
    let started!: () => void;
    const startedPromise = new Promise<void>((resolve) => {
      started = resolve;
    });

    const fetchImpl: typeof globalThis.fetch = (_input, init) =>
      new Promise<Response>((_resolve, reject) => {
        started();
        init?.signal?.addEventListener("abort", () => {
          aborted = true;
          reject(new DOMException("aborted", "AbortError"));
        });
      });

    await Effect.runPromise(
      Effect.gen(function* () {
        const fiber = yield* Effect.forkChild(validate(fetchImpl, { jwksTimeoutMs: 5_000 }));
        yield* Effect.promise(() => startedPromise);
        yield* Fiber.interrupt(fiber);
      }),
    );

    expect(aborted).toBe(true);
  });
});
