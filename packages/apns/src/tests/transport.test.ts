import { describe, expect, it } from "vitest";
import { Effect, Fiber, Schema } from "effect";
import { TestClock } from "effect/testing";
import { createHmac } from "node:crypto";
import { EventEmitter } from "node:events";
import {
  ApnsError,
  ApnsRelayPushRequest,
  MtlsPushTransport,
  NoopPushTransport,
  RelayPushTransport,
  buildApnsRequest,
  relaySignature,
} from "../transport.js";
import { NodePushTransport } from "../node.js";

describe("APNs push request", () => {
  it("uses Apple's MDM push shape", () => {
    const request = buildApnsRequest({
      pushToken: "abcd1234",
      pushMagic: "magic-1",
      topic: "com.apple.mgmt.External.tenant",
    });

    expect(request.url).toBe("https://api.push.apple.com/3/device/abcd1234");
    expect(request.method).toBe("POST");
    expect(request.headers).toEqual({
      "apns-topic": "com.apple.mgmt.External.tenant",
      "apns-push-type": "mdm",
      "apns-priority": "10",
      "content-type": "application/json",
    });
    expect(JSON.parse(request.body)).toEqual({ mdm: "magic-1" });
  });

  it("delivers through an mTLS Fetcher binding", async () => {
    let captured: Request | undefined;

    const transport = MtlsPushTransport({
      fetch: async (request) => {
        captured = request;

        return new Response(null, { status: 200 });
      },
    });

    await Effect.runPromise(
      transport.push({
        pushToken: "abcd1234",
        pushMagic: "magic-1",
        topic: "com.apple.mgmt.External.tenant",
      }),
    );

    expect(captured?.url).toBe("https://api.push.apple.com/3/device/abcd1234");
    expect(captured?.headers.get("apns-push-type")).toBe("mdm");
    expect(await captured?.text()).toBe(JSON.stringify({ mdm: "magic-1" }));
  });

  it("surfaces rejected pushes as ApnsError", async () => {
    const transport = MtlsPushTransport({
      fetch: async () => new Response("BadDeviceToken", { status: 400 }),
    });

    const error = await Effect.runPromise(
      Effect.flip(
        transport.push({
          pushToken: "bad",
          pushMagic: "magic-1",
          topic: "com.apple.mgmt.External.tenant",
        }),
      ),
    );

    expect(error).toBeInstanceOf(ApnsError);
    expect(error.message).toContain("400");
  });
});

describe("APNs relay request body", () => {
  const input = {
    pushToken: "abcd1234",
    pushMagic: "magic-1",
    topic: "com.apple.mgmt.External.tenant",
  };

  it("requires the tenant certificate and private key", () => {
    expect(Schema.is(ApnsRelayPushRequest)(input)).toBe(false);
    expect(
      Schema.is(ApnsRelayPushRequest)({
        ...input,
        certPem: "certificate",
        privateKeyPem: "private-key",
      }),
    ).toBe(true);
  });
});

describe("APNs relay transport", () => {
  it("signs the timestamp and body with HMAC-SHA256", async () => {
    const secret = "relay-secret";
    const timestamp = "1700000000";
    const body = JSON.stringify({ pushToken: "abcd" });
    const signature = await relaySignature(secret, timestamp, body);

    const expected = createHmac("sha256", secret).update(`${timestamp}.${body}`).digest("hex");
    expect(signature).toBe(expected);
  });

  it("posts an HMAC-signed request to the relay", async () => {
    let captured: { url: string; init: RequestInit } | undefined;

    const transport = RelayPushTransport({
      url: "https://relay.test/apns",
      secret: "relay-secret",
      now: () => 1_700_000_000,
      fetch: async (input: RequestInfo | URL, init?: RequestInit) => {
        captured = { url: String(input), init: init ?? {} };

        return new Response("", { status: 200 });
      },
    });

    await Effect.runPromise(
      transport.push({
        pushToken: "abcd1234",
        pushMagic: "magic-1",
        topic: "com.apple.mgmt.External.tenant",
        certPem: "CERT",
        privateKeyPem: "KEY",
      }),
    );

    expect(captured?.url).toBe("https://relay.test/apns");
    expect(captured?.init.method).toBe("POST");
    const headers = new Headers(captured?.init.headers);
    expect(headers.get("content-type")).toBe("application/json");

    const body = String(captured?.init.body ?? "");
    expect(JSON.parse(body)).toEqual({
      pushToken: "abcd1234",
      pushMagic: "magic-1",
      topic: "com.apple.mgmt.External.tenant",
      certPem: "CERT",
      privateKeyPem: "KEY",
    });

    const expected = createHmac("sha256", "relay-secret")
      .update(`1700000000.${body}`)
      .digest("hex");

    expect(headers.get("x-apns-timestamp")).toBe("1700000000");
    expect(headers.get("x-apns-signature")).toBe(expected);
  });

  it("reports failures from the relay", async () => {
    const transport = RelayPushTransport({
      url: "https://relay.test/apns",
      secret: "relay-secret",
      fetch: async () => new Response("nope", { status: 502 }),
    });

    const error = await Effect.runPromise(
      Effect.flip(
        transport.push({
          pushToken: "abcd",
          pushMagic: "magic",
          topic: "com.apple.mgmt.External.tenant",
        }),
      ),
    );

    expect(error.message).toContain("502");
  });
});

describe("APNs direct transport tenant selection", () => {
  const okSession = () => {
    const request = Object.assign(new EventEmitter(), {
      end: () =>
        queueMicrotask(() => {
          request.emit("response", { ":status": 200 });
          request.emit("end");
        }),
    });
    const session = Object.assign(new EventEmitter(), {
      close: () => {},
      destroy: () => {},
      setTimeout: () => {},
      request: () => request,
    });

    return session;
  };

  it("uses the certificate supplied for each push instead of a cached default", async () => {
    const seen: Array<{ origin: string; cert: string; key: string }> = [];
    const transport = NodePushTransport({
      connect: (origin, options) => {
        if (!options || typeof options !== "object" || !("cert" in options) || !("key" in options))
          throw new Error("expected the per-tenant TLS credentials");

        seen.push({
          origin: String(origin),
          cert: String(options.cert),
          key: String(options.key),
        });

        // SAFETY: the fake session implements the http2 surface the transport
        // calls (setTimeout, on/off, request, close, destroy).
        return okSession() as never;
      },
    });

    await Effect.runPromise(
      transport.push({
        pushToken: "token-a",
        pushMagic: "magic-a",
        topic: "com.apple.mgmt.External.a",
        certPem: "CERT-A",
        privateKeyPem: "KEY-A",
      }),
    );
    await Effect.runPromise(
      transport.push({
        pushToken: "token-b",
        pushMagic: "magic-b",
        topic: "com.apple.mgmt.External.b",
        certPem: "CERT-B",
        privateKeyPem: "KEY-B",
      }),
    );

    expect(seen).toEqual([
      { origin: "https://api.push.apple.com", cert: "CERT-A", key: "KEY-A" },
      { origin: "https://api.push.apple.com", cert: "CERT-B", key: "KEY-B" },
    ]);
  });

  it("closes the HTTP/2 session after a successful push", async () => {
    let closed = 0;
    let destroyed = 0;
    const request = Object.assign(new EventEmitter(), {
      end: () =>
        queueMicrotask(() => {
          request.emit("response", { ":status": 200 });
          request.emit("end");
        }),
    });
    const session = Object.assign(new EventEmitter(), {
      close: () => {
        closed++;
      },
      destroy: () => {
        destroyed++;
      },
      setTimeout: () => {},
      request: () => request,
    });
    const transport = NodePushTransport({
      certPem: "CERT",
      privateKeyPem: "KEY",
      // SAFETY: the fake session implements the http2 surface used by the
      // transport and never opens a socket.
      connect: () => session as never,
    });

    await Effect.runPromise(
      transport.push({
        pushToken: "token-a",
        pushMagic: "magic-a",
        topic: "com.apple.mgmt.External.a",
      }),
    );

    expect(closed).toBe(1);
    expect(destroyed).toBe(1);
  });

  it("refuses a push with no tenant credential rather than reusing another tenant's", async () => {
    const transport = NodePushTransport();

    const error = await Effect.runPromise(
      Effect.flip(
        transport.push({
          pushToken: "token-a",
          pushMagic: "magic-a",
          topic: "com.apple.mgmt.External.a",
        }),
      ),
    );

    expect(error).toMatchObject({ reason: "certificate" });
  });
});

describe("APNs outbound timeouts", () => {
  const push = (transport: ReturnType<typeof MtlsPushTransport>) =>
    Effect.runPromise(
      Effect.flip(
        transport.push({
          pushToken: "abcd",
          pushMagic: "magic",
          topic: "com.apple.mgmt.External.tenant",
        }),
      ),
    );

  /** Fetch-backed transports use an Effect deadline; drive it virtually. */
  const pushWithClock = (transport: ReturnType<typeof MtlsPushTransport>, started: Promise<void>) =>
    Effect.runPromise(
      Effect.gen(function* () {
        const fiber = yield* Effect.forkChild(
          Effect.flip(
            transport.push({
              pushToken: "abcd",
              pushMagic: "magic",
              topic: "com.apple.mgmt.External.tenant",
            }),
          ),
          { startImmediately: true },
        );
        // Do not advance the clock before the child has installed its timer;
        // under CI load a single yieldNow is not a reliable scheduling gate.
        yield* Effect.promise(() => started);
        yield* TestClock.adjust("25 millis");
        return yield* Fiber.join(fiber);
      }).pipe(Effect.provide(TestClock.layer())),
    );

  it("aborts a hung mTLS fetch", async () => {
    let aborted: AbortSignal | undefined;
    let markStarted!: () => void;
    const started = new Promise<void>((resolve) => {
      markStarted = resolve;
    });

    const transport = MtlsPushTransport({
      timeoutMs: 25,
      fetch: (request: Request) =>
        new Promise<Response>((_resolve, reject) => {
          aborted = request.signal;
          markStarted();
          request.signal.addEventListener("abort", () =>
            reject(new DOMException("aborted", "AbortError")),
          );
        }),
    });

    const error = await pushWithClock(transport, started);
    expect(error).toBeInstanceOf(ApnsError);
    expect(error.message).toContain("timed out");
    expect(aborted?.aborted).toBe(true);
  });

  it("aborts a hung relay fetch", async () => {
    let markStarted!: () => void;
    const started = new Promise<void>((resolve) => {
      markStarted = resolve;
    });

    const transport = RelayPushTransport({
      url: "https://relay.test/apns",
      secret: "relay-secret",
      timeoutMs: 25,
      fetch: (_input: RequestInfo | URL, init?: RequestInit) =>
        new Promise<Response>((_resolve, reject) => {
          markStarted();
          init?.signal?.addEventListener("abort", () =>
            reject(new DOMException("aborted", "AbortError")),
          );
        }),
    });

    const error = await pushWithClock(transport, started);
    expect(error).toBeInstanceOf(ApnsError);
    expect(error.message).toContain("timed out");
  });

  it("closes the HTTP/2 session when the connection stalls", async () => {
    // A stalled connect never emits a response, so only the session's deadline
    // callback can settle the push. Firing it on the next microtask keeps the
    // test deterministic and avoids a real socket and a generated key pair.
    const request = Object.assign(new EventEmitter(), { end: () => {} });
    let destroyed = 0;
    const session = Object.assign(new EventEmitter(), {
      close: () => {},
      destroy: () => {
        destroyed++;
      },
      setTimeout: (_ms: number, onStall: () => void) => {
        queueMicrotask(onStall);
      },
      request: () => request,
    });

    const transport = NodePushTransport({
      certPem: "CERT",
      privateKeyPem: "KEY",
      timeoutMs: 25,
      connect: () => session as never,
    });

    const error = await push(transport);

    expect(error).toBeInstanceOf(ApnsError);
    expect(error).toMatchObject({ reason: "timeout" });
    expect(error.message).toContain("timed out");
    expect(destroyed).toBe(1);
  });

  it("reports a connect failure with a typed reason", async () => {
    const transport = NodePushTransport({
      certPem: "CERT",
      privateKeyPem: "KEY",
      connect: () => {
        throw new Error("TLS handshake failed");
      },
    });

    const error = await push(transport);

    expect(error).toMatchObject({ reason: "connect" });
    expect(error.message).toContain("connection failed");
  });

  it("reports a request failure with a typed reason", async () => {
    const request = Object.assign(new EventEmitter(), {
      end: () => queueMicrotask(() => request.emit("error", new Error("stream reset"))),
    });
    const session = Object.assign(new EventEmitter(), {
      close: () => {},
      destroy: () => {},
      setTimeout: () => {},
      request: () => request,
    });

    const transport = NodePushTransport({
      certPem: "CERT",
      privateKeyPem: "KEY",
      connect: () => session as never,
    });

    const error = await push(transport);

    expect(error).toMatchObject({ reason: "request" });
    expect(error.message).toContain("request failed");
  });

  it("reports a rejected push with a typed reason and Apple's body", async () => {
    const request = Object.assign(new EventEmitter(), {
      end: () =>
        queueMicrotask(() => {
          request.emit("response", { ":status": 400 });
          request.emit("data", Buffer.from("BadDeviceToken"));
          request.emit("end");
        }),
    });
    const session = Object.assign(new EventEmitter(), {
      close: () => {},
      destroy: () => {},
      setTimeout: () => {},
      request: () => request,
    });

    const transport = NodePushTransport({
      certPem: "CERT",
      privateKeyPem: "KEY",
      connect: () => session as never,
    });

    const error = await push(transport);

    expect(error).toMatchObject({ reason: "rejected" });
    expect(error.message).toContain("400");
    expect(error.message).toContain("BadDeviceToken");
  });

  it("closes the HTTP/2 session when the parent fiber is interrupted", async () => {
    const request = Object.assign(new EventEmitter(), { end: () => {} });
    let destroyed = 0;
    const session = Object.assign(new EventEmitter(), {
      close: () => {},
      destroy: () => {
        destroyed++;
      },
      setTimeout: () => {},
      request: () => request,
    });

    const transport = NodePushTransport({
      certPem: "CERT",
      privateKeyPem: "KEY",
      connect: () => session as never,
    });

    await Effect.runPromise(
      Effect.gen(function* () {
        const fiber = yield* Effect.forkChild(
          transport.push({
            pushToken: "abcd",
            pushMagic: "magic",
            topic: "com.apple.mgmt.External.tenant",
          }),
          { startImmediately: true },
        );

        yield* Fiber.interrupt(fiber);
      }),
    );

    expect(destroyed).toBe(1);
  });
});

describe("APNs noop transport", () => {
  it("reports unavailable with a clear error", async () => {
    const transport = NoopPushTransport("relay not configured");
    expect(transport.available).toBe(false);

    const error = await Effect.runPromise(
      Effect.flip(
        transport.push({
          pushToken: "abcd",
          pushMagic: "magic",
          topic: "com.apple.mgmt.External.tenant",
        }),
      ),
    );

    expect(error).toBeInstanceOf(ApnsError);
    expect(error.message).toBe("relay not configured");
  });
});
