import { Cause, Effect, Exit, Fiber, Layer, Schema } from "effect";
import { FetchHttpClient, HttpClient, HttpClientResponse } from "effect/http";
import { describe, expect, it } from "vitest";
import { HttpClientTest } from "./httpClient.js";
import { schema } from "@mattrax/enterprise-core";
import { sealSecret } from "@mattrax/crypto";
import {
  WEBHOOK_SIGNATURE_HEADER,
  WEBHOOK_TIMESTAMP_HEADER,
  webhookUrlProblem,
} from "@mattrax/enterprise-domain";
import {
  dispatchWebhookEvent,
  deliverQueuedWebhook,
  enqueueWebhookEvent,
  retryFailedWebhookDeliveries,
  sendTestWebhook,
  signWebhookDelivery,
  verifyWebhookSignature,
  WebhookDeliveryConfig,
  WebhookUrlPolicyLive,
  webhookDeliveryConfig,
} from "@mattrax/mdm-core";
import { WebhookDestinationPolicyTest, WebhookUrlPolicyTest } from "@mattrax/mdm-core/testing";
import type { WebhookDeliveryConfigService, WebhookEndpointRow } from "@mattrax/mdm-core";
import { dbRows, makeDb, tableName } from "./fake-db.js";

const authSecret = "webhook-test-secret";

const now = new Date("2026-11-11T10:00:00.000Z");

const run = <A, E, R>(effect: Effect.Effect<A, E, R>) =>
  Effect.runPromise(
    effect.pipe(
      Effect.provide(HttpClientTest),
      Effect.provide(WebhookDestinationPolicyTest),
    ) as Effect.Effect<A, E, never>,
  );

/** Fake platform fetch supplied through the shared Effect HTTP layer. */
const transportLayer = (fetchImpl: typeof globalThis.fetch) =>
  FetchHttpClient.layer.pipe(Layer.provide(Layer.succeed(FetchHttpClient.Fetch, fetchImpl)));

const runWithFetch = <A, E>(effect: Effect.Effect<A, E, any>, fetchImpl: typeof globalThis.fetch) =>
  Effect.runPromise(
    effect.pipe(
      Effect.provide(transportLayer(fetchImpl)),
      Effect.provide(WebhookDestinationPolicyTest),
    ) as Effect.Effect<A, E, never>,
  );

/** Override the deployment-owned delivery tuning for one test. */
const withDeliveryConfig =
  (overrides: Partial<WebhookDeliveryConfigService> = {}) =>
  <A, E, R>(effect: Effect.Effect<A, E, R>) =>
    effect.pipe(
      Effect.provideService(WebhookDeliveryConfig, webhookDeliveryConfig(overrides)),
    );

/** Fetch fake that records each call's init and returns a fixed response. */
const countingFetch = (response: () => Response = () => new Response("ok", { status: 200 })) => {
  const calls: Array<RequestInit | undefined> = [];
  const fetch: typeof globalThis.fetch = async (_input, init) => {
    calls.push(init);

    return response();
  };

  return { calls, fetch };
};

const endpoint = (overrides: Partial<WebhookEndpointRow> = {}): WebhookEndpointRow => ({
  id: "wh_1",
  organizationId: "org-1",
  url: "https://hooks.example.com/mattrax",
  secret: "",
  secretPrefix: "abcd",
  description: null,
  eventFilters: [],
  enabled: true,
  lastDeliveryAt: null,
  lastDeliveryStatus: null,
  consecutiveFailures: 0,
  createdAt: now,
  updatedAt: now,
  ...overrides,
});

const setup = async (overrides: Partial<WebhookEndpointRow> = {}) => {
  const secret = "whsec_test_secret";

  const db = makeDb({
    [tableName(schema.webhookEndpoint)]: [
      endpoint({ ...overrides, secret: await sealSecret(authSecret, secret) }),
    ],
  });

  return { db, secret };
};

const setupMany = async (count: number) => {
  const sealed = await sealSecret(authSecret, "whsec_test_secret");

  return makeDb({
    [tableName(schema.webhookEndpoint)]: Array.from({ length: count }, (_, index) =>
      endpoint({
        id: `wh_${index}`,
        url: `https://hooks.example.com/${index}`,
        secret: sealed,
      }),
    ),
  });
};

const deliveries = (db: ReturnType<typeof makeDb>) => dbRows(db, tableName(schema.webhookDelivery));

const endpoints = (db: ReturnType<typeof makeDb>) => dbRows(db, tableName(schema.webhookEndpoint));

// SAFETY: The fake store implements only the Drizzle query chains these webhook
// tests exercise; it is not assignable to the full `Db["Service"]` surface.
const webhookDb = (db: ReturnType<typeof makeDb>) => db as never;

describe("webhook signatures", () => {
  it("signs timestamp + body and verifies constant-time", async () => {
    const body = JSON.stringify({ id: "evt_1", type: "device.enrolled" });
    const timestamp = Math.floor(now.getTime() / 1000);
    const signature = await signWebhookDelivery("whsec_test_secret", timestamp, body);

    expect(signature).toMatch(/^[0-9a-f]{64}$/);
    expect(
      await verifyWebhookSignature({
        secret: "whsec_test_secret",
        body,
        signatureHeader: `t=${timestamp},v1=${signature}`,
        nowSeconds: timestamp,
      }),
    ).toBe(true);
    expect(
      await verifyWebhookSignature({
        secret: "whsec_test_secret",
        body: `${body} `,
        signatureHeader: `t=${timestamp},v1=${signature}`,
        nowSeconds: timestamp,
      }),
    ).toBe(false);
    expect(
      await verifyWebhookSignature({
        secret: "wrong",
        body,
        signatureHeader: `t=${timestamp},v1=${signature}`,
        nowSeconds: timestamp,
      }),
    ).toBe(false);
  });

  it("rejects stale timestamps and malformed headers", async () => {
    const body = "{}";
    const timestamp = Math.floor(now.getTime() / 1000);
    const signature = await signWebhookDelivery("whsec_test_secret", timestamp, body);
    expect(
      await verifyWebhookSignature({
        secret: "whsec_test_secret",
        body,
        signatureHeader: `t=${timestamp},v1=${signature}`,
        nowSeconds: timestamp + 301,
      }),
    ).toBe(false);
    expect(
      await verifyWebhookSignature({
        secret: "whsec_test_secret",
        body,
        signatureHeader: "v1=abc",
        nowSeconds: timestamp,
      }),
    ).toBe(false);
  });

  describe("header and clock matrix", () => {
    const secret = "whsec_test_secret";
    const body = JSON.stringify({ id: "evt_matrix", type: "device.enrolled" });
    const baseTimestamp = Math.floor(now.getTime() / 1000);

    type Case = {
      readonly name: string;
      readonly header: (signature: string, timestamp: number) => string;
      /** Seconds added to the signing timestamp when verifying. */
      readonly nowOffsetSeconds?: number;
      readonly expected: boolean;
    };

    const cases: Case[] = [
      {
        name: "accepts a valid header",
        header: (signature, timestamp) => `t=${timestamp},v1=${signature}`,
        expected: true,
      },
      {
        name: "accepts when one of several v1 values matches",
        header: (signature, timestamp) => `t=${timestamp},v1=${"0".repeat(64)},v1=${signature}`,
        expected: true,
      },
      {
        name: "ignores unknown scheme parts",
        header: (signature, timestamp) => `t=${timestamp},v2=${"0".repeat(64)},v1=${signature}`,
        expected: true,
      },
      {
        name: "accepts a timestamp exactly 300 seconds old",
        header: (signature, timestamp) => `t=${timestamp},v1=${signature}`,
        nowOffsetSeconds: 300,
        expected: true,
      },
      {
        name: "accepts a timestamp exactly 300 seconds in the future",
        header: (signature, timestamp) => `t=${timestamp},v1=${signature}`,
        nowOffsetSeconds: -300,
        expected: true,
      },
      {
        name: "rejects a timestamp 301 seconds old",
        header: (signature, timestamp) => `t=${timestamp},v1=${signature}`,
        nowOffsetSeconds: 301,
        expected: false,
      },
      {
        name: "rejects a timestamp 301 seconds in the future",
        header: (signature, timestamp) => `t=${timestamp},v1=${signature}`,
        nowOffsetSeconds: -301,
        expected: false,
      },
      {
        name: "rejects the epoch timestamp (t=0)",
        header: (signature) => `t=0,v1=${signature}`,
        expected: false,
      },
      {
        name: "rejects a non-numeric timestamp",
        header: (signature) => `t=not-a-number,v1=${signature}`,
        expected: false,
      },
      {
        name: "rejects a header with t but no v1",
        header: (_signature, timestamp) => `t=${timestamp}`,
        expected: false,
      },
      {
        name: "rejects an empty signature",
        header: (_signature, timestamp) => `t=${timestamp},v1=`,
        expected: false,
      },
      {
        name: "rejects an unknown scheme with no v1",
        header: (signature, timestamp) => `t=${timestamp},v2=${signature}`,
        expected: false,
      },
    ];

    it.each(cases)("$name", async ({ header, nowOffsetSeconds = 0, expected }) => {
      const signature = await signWebhookDelivery(secret, baseTimestamp, body);

      await expect(
        verifyWebhookSignature({
          secret,
          body,
          signatureHeader: header(signature, baseTimestamp),
          nowSeconds: baseTimestamp + nowOffsetSeconds,
        }),
      ).resolves.toBe(expected);
    });
  });
});

describe("webhook URL guard", () => {
  it("accepts a public HTTPS URL", () => {
    expect(webhookUrlProblem("https://hooks.example.com/mattrax")).toBeNull();
  });

  it.each([
    "http://hooks.example.com/mattrax",
    "https://localhost/hooks",
    "https://api.local/hooks",
    "https://127.0.0.1/hooks",
    "https://10.0.0.5/hooks",
    "https://192.168.1.10/hooks",
    "https://172.20.1.1/hooks",
    "https://169.254.169.254/latest/meta-data",
    "https://[::1]/hooks",
    "https://[::ffff:7f00:1]/hooks",
    "https://[::ffff:0:10.0.0.1]/hooks",
    "https://[2001:db8::1]/hooks",
    "https://[fd00::1]/hooks",
    "https://intranet/hooks",
    "https://user:pass@hooks.example.com/",
  ])("rejects %s", (url) => {
    expect(webhookUrlProblem(url)).not.toBeNull();
  });
});

describe("webhook delivery URL policy", () => {
  it.each([
    "https://127.0.0.1/hooks",
    "https://10.0.0.5/hooks",
    "https://192.168.1.10/hooks",
    "https://localhost/hooks",
    "https://[::1]/hooks",
  ])("the live policy rejects %s before any request", async (url) => {
    const { db } = await setup({ url });
    const { calls, fetch } = countingFetch();

    await runWithFetch(
      dispatchWebhookEvent(
        webhookDb(db),
        { organizationId: "org-1", type: "device.enrolled" },
        { authSecret, now },
      ).pipe(Effect.provide(WebhookUrlPolicyLive)),
      fetch,
    );

    expect(calls).toEqual([]);
    expect(deliveries(db)[0]).toMatchObject({
      status: "failed",
      responseStatus: null,
      error: expect.stringMatching(/^Webhook URLs must not target/),
    });
  });

  it("the default reference applies the live guard without an explicit layer", async () => {
    const { db } = await setup({ url: "https://127.0.0.1/hooks" });
    const { calls, fetch } = countingFetch();

    await runWithFetch(
      dispatchWebhookEvent(
        webhookDb(db),
        { organizationId: "org-1", type: "device.enrolled" },
        { authSecret, now },
      ),
      fetch,
    );

    expect(calls).toEqual([]);
    expect(deliveries(db)[0]).toMatchObject({
      status: "failed",
      error: expect.stringMatching(/^Webhook URLs must not target/),
    });
  });

  it("the test policy allows loopback and still rejects private networks", async () => {
    const privateEndpoint = await setup({ url: "https://10.0.0.5/hooks" });
    const { calls: privateCalls, fetch: privateFetch } = countingFetch();

    await runWithFetch(
      dispatchWebhookEvent(
        webhookDb(privateEndpoint.db),
        { organizationId: "org-1", type: "device.enrolled" },
        { authSecret, now },
      ).pipe(Effect.provide(WebhookUrlPolicyTest)),
      privateFetch,
    );

    expect(privateCalls).toEqual([]);
    expect(deliveries(privateEndpoint.db)[0]).toMatchObject({
      status: "failed",
      error: expect.stringMatching(/^Webhook URLs must not target/),
    });
  });

  it("the test policy allows a loopback endpoint", async () => {
    const { db } = await setup({ url: "https://127.0.0.1:8443/hooks" });
    const { calls, fetch } = countingFetch();

    await runWithFetch(
      dispatchWebhookEvent(
        webhookDb(db),
        { organizationId: "org-1", type: "device.enrolled" },
        { authSecret, now },
      ).pipe(Effect.provide(WebhookUrlPolicyTest)),
      fetch,
    );

    expect(calls).toHaveLength(1);
    expect(deliveries(db)[0]).toMatchObject({ status: "succeeded", responseStatus: 200 });
  });
});

describe("webhook delivery", () => {
  it("durably enqueues before any network I/O and recovers queued rows", async () => {
    const { db } = await setup();
    const { calls, fetch } = countingFetch();
    const event = {
      organizationId: "org-1",
      type: "device.enrolled" as const,
      id: "evt_durable",
    };

    const ids = await runWithFetch(
      enqueueWebhookEvent(webhookDb(db), event, { authSecret, now }),
      fetch,
    );

    expect(ids).toHaveLength(1);
    expect(calls).toEqual([]);
    expect(deliveries(db)[0]).toMatchObject({ attempt: 0, eventId: "evt_durable" });

    // Simulate a crash before the in-process worker runs: maintenance finds
    // the persisted attempt-0 row and completes it.
    const retried = await runWithFetch(
      retryFailedWebhookDeliveries(webhookDb(db), { authSecret, now }),
      fetch,
    );

    expect(retried).toMatchObject({ retried: 1, succeeded: 1, failed: 0 });
    expect(calls).toHaveLength(1);
    expect(deliveries(db)[0]).toMatchObject({ attempt: 1, status: "succeeded" });
  });

it("writes attempt-0 rows in one batched insert for every matching endpoint", async () => {
    const db = await setupMany(6);
    const { fetch } = countingFetch();

    const ids = await runWithFetch(
      enqueueWebhookEvent(
        webhookDb(db),
        { organizationId: "org-1", type: "device.enrolled", id: "evt_batch" },
        { authSecret, now },
      ),
      fetch,
    );

    expect(ids).toHaveLength(6);
    expect(deliveries(db)).toHaveLength(6);
    expect(db.queries.filter((query) => query.table === tableName(schema.webhookDelivery))).toEqual([
      expect.objectContaining({ operation: "insert" }),
    ]);
    expect(db.queries).toHaveLength(2);
  });

  it("loads a queued delivery and its endpoint with one joined read", async () => {
    const { db } = await setup();
    const { fetch } = countingFetch();
    const [id] = await runWithFetch(
      enqueueWebhookEvent(
        webhookDb(db),
        { organizationId: "org-1", type: "device.enrolled", id: "evt_joined" },
        { authSecret, now },
      ),
      fetch,
    );

    db.queries.length = 0;

    await runWithFetch(deliverQueuedWebhook(webhookDb(db), id!, { authSecret, now }), fetch);

    expect(db.queries.map((query) => `${query.operation}:${query.table}`)).toEqual([
      `select:${tableName(schema.webhookDelivery)}`,
      `update:${tableName(schema.webhookDelivery)}`,
      `update:${tableName(schema.webhookEndpoint)}`,
    ]);
    expect(deliveries(db)[0]).toMatchObject({ attempt: 1, status: "succeeded" });
  });

  it("completes a durable queue row without inserting a duplicate attempt", async () => {
    const { db } = await setup();
    const { fetch } = countingFetch();
    const [id] = await runWithFetch(
      enqueueWebhookEvent(
        webhookDb(db),
        { organizationId: "org-1", type: "device.enrolled" },
        { authSecret, now },
      ),
      fetch,
    );

    await runWithFetch(deliverQueuedWebhook(webhookDb(db), id!, { authSecret, now }), fetch);

    expect(deliveries(db)).toHaveLength(1);
    expect(deliveries(db)[0]).toMatchObject({ attempt: 1, status: "succeeded" });
  });

  it("filters by event and records a successful delivery", async () => {
    const { db, secret } = await setup({ eventFilters: ["device.enrolled"] });

    const { calls, fetch } = countingFetch();

    await runWithFetch(
      dispatchWebhookEvent(
        webhookDb(db),
        {
          organizationId: "org-1",
          type: "device.enrolled",
          data: { targetType: "device", targetId: "device-1" },
          id: "evt_1",
          occurredAt: now,
        },
        { authSecret, now },
      ),
      fetch,
    );

    expect(calls).toHaveLength(1);
    const request = calls[0];
    const headers = new Headers(request?.headers);
    const timestamp = Number(headers.get(WEBHOOK_TIMESTAMP_HEADER));
    const header = headers.get(WEBHOOK_SIGNATURE_HEADER);
    // The Effect HTTP client sends text bodies as bytes; decode them back.
    const raw = Schema.decodeUnknownSync(Schema.Union([Schema.String, Schema.Uint8Array]))(
      request?.body,
    );
    const body = typeof raw === "string" ? raw : new TextDecoder().decode(raw);
    expect(
      await verifyWebhookSignature({
        secret,
        body,
        signatureHeader: header ?? "",
        nowSeconds: timestamp,
      }),
    ).toBe(true);

    const rows = deliveries(db);
    expect(rows).toHaveLength(1);
    expect(rows[0]).toMatchObject({
      endpointId: "wh_1",
      organizationId: "org-1",
      event: "device.enrolled",
      eventId: "evt_1",
      status: "succeeded",
      attempt: 1,
      responseStatus: 200,
      error: null,
    });
    expect(endpoints(db)[0]).toMatchObject({
      lastDeliveryStatus: "succeeded",
      consecutiveFailures: 0,
    });

    // A different event is filtered out and produces no extra delivery.
    await runWithFetch(
      dispatchWebhookEvent(
        webhookDb(db),
        { organizationId: "org-1", type: "device.unenrolled" },
        { authSecret, now },
      ),
      fetch,
    );
    expect(calls).toHaveLength(1);
    expect(deliveries(db)).toHaveLength(1);
  });

  it("treats an empty filter as all events", async () => {
    const { db } = await setup({ eventFilters: [] });
    const { calls, fetch } = countingFetch(() => new Response("ok", { status: 204 }));
    await runWithFetch(
      dispatchWebhookEvent(
        webhookDb(db),
        { organizationId: "org-1", type: "device.unenrolled" },
        { authSecret, now },
      ),
      fetch,
    );
    expect(calls).toHaveLength(1);
  });

  it("uses a shared Effect HttpClient Layer without an injected fetch", async () => {
    const { db } = await setup();
    const requests: string[] = [];
    const client = HttpClient.make((request) => {
      requests.push(request.url);

      return Effect.succeed(
        HttpClientResponse.fromWeb(request, new Response(null, { status: 204 })),
      );
    });

    await run(
      dispatchWebhookEvent(
        webhookDb(db),
        { organizationId: "org-1", type: "device.enrolled", id: "evt_shared_client" },
        { authSecret, now },
      ).pipe(Effect.provideService(HttpClient.HttpClient, client)),
    );

    expect(requests).toEqual(["https://hooks.example.com/mattrax"]);
    expect(deliveries(db)[0]).toMatchObject({ status: "succeeded", responseStatus: 204 });
  });

  it("delivers durable queued rows through the shared HttpClient Layer", async () => {
    const { db } = await setup();
    const requests: string[] = [];
    const client = HttpClient.make((request) => {
      requests.push(request.url);

      return Effect.succeed(
        HttpClientResponse.fromWeb(request, new Response(null, { status: 204 })),
      );
    });
    const provideClient = <A>(effect: Effect.Effect<A, unknown, HttpClient.HttpClient>) =>
      effect.pipe(
        Effect.provideService(HttpClient.HttpClient, client),
        Effect.provide(WebhookDestinationPolicyTest),
      );
    const [id] = await Effect.runPromise(
      provideClient(
        enqueueWebhookEvent(
          webhookDb(db),
          { organizationId: "org-1", type: "device.enrolled", id: "evt_queued_client" },
          { authSecret, now },
        ),
      ),
    );

    expect(requests).toEqual([]);
    await Effect.runPromise(
      provideClient(deliverQueuedWebhook(webhookDb(db), id!, { authSecret, now })),
    );
    expect(requests).toEqual(["https://hooks.example.com/mattrax"]);
    expect(deliveries(db)[0]).toMatchObject({ attempt: 1, status: "succeeded" });
  });

  it("never delivers to a different tenant's endpoint", async () => {
    const { db } = await setup();
    const { calls, fetch } = countingFetch();
    await runWithFetch(
      dispatchWebhookEvent(
        webhookDb(db),
        { organizationId: "org-2", type: "device.enrolled" },
        { authSecret, now },
      ),
      fetch,
    );
    expect(calls).toEqual([]);
    expect(deliveries(db)).toHaveLength(0);
  });

  it("records a failed delivery and increments the failure counter", async () => {
    const { db } = await setup({ consecutiveFailures: 2 });
    const { fetch } = countingFetch(() => new Response("nope", { status: 503 }));
    await runWithFetch(
      dispatchWebhookEvent(
        webhookDb(db),
        { organizationId: "org-1", type: "device.enrolled", id: "evt_fail" },
        { authSecret, now },
      ),
      fetch,
    );

    const rows = deliveries(db);
    expect(rows).toHaveLength(1);
    expect(rows[0]).toMatchObject({
      status: "failed",
      responseStatus: 503,
      attempt: 1,
      error: "Endpoint responded with HTTP 503",
    });
    expect(endpoints(db)[0]).toMatchObject({
      lastDeliveryStatus: "failed",
      consecutiveFailures: 3,
    });
  });

  it("swallows network errors instead of failing the caller", async () => {
    const { db } = await setup();

    const fetch: typeof globalThis.fetch = async () => {
      throw new Error("connection refused");
    };

    await expect(
      runWithFetch(
        dispatchWebhookEvent(
          webhookDb(db),
          { organizationId: "org-1", type: "device.enrolled" },
          { authSecret, now },
        ),
        fetch,
      ),
    ).resolves.toBeUndefined();
    expect(deliveries(db)[0]).toMatchObject({
      status: "failed",
      responseStatus: null,
      error: "Error: connection refused",
    });
  });

  it("preserves interruption instead of turning it into a delivery failure", async () => {
    const { db } = await setup();
    let started!: () => void;
    const startedPromise = new Promise<void>((resolve) => {
      started = resolve;
    });
    const fetch: typeof globalThis.fetch = (_input, init) =>
      new Promise<Response>((_resolve, reject) => {
        started();
        init?.signal?.addEventListener("abort", () =>
          reject(new DOMException("aborted", "AbortError")),
        );
      });

    await Effect.runPromise(
      Effect.gen(function* () {
        const fiber = yield* Effect.forkChild(
          dispatchWebhookEvent(
            webhookDb(db),
            { organizationId: "org-1", type: "device.enrolled" },
            { authSecret, now },
          ).pipe(
            Effect.provide(transportLayer(fetch)),
            Effect.provide(WebhookDestinationPolicyTest),
          ),
          { startImmediately: true },
        );
        yield* Effect.promise(() => startedPromise);
        yield* Fiber.interrupt(fiber);
        const exit = yield* Fiber.await(fiber);

        expect(Exit.isFailure(exit) && Cause.hasInterrupts(exit.cause)).toBe(true);
      }),
    );
  });

  it("does not deliver when no signing secret is configured", async () => {
    const { db } = await setup();
    const { calls, fetch } = countingFetch();
    await runWithFetch(
      dispatchWebhookEvent(
        webhookDb(db),
        { organizationId: "org-1", type: "device.enrolled" },
        { now },
      ),
      fetch,
    );
    expect(calls).toEqual([]);
  });

  it("sends a test event regardless of filters", async () => {
    const { db } = await setup({ eventFilters: ["device.enrolled"] });
    const { fetch } = countingFetch();

    const stored = endpoints(db)[0];

    const testEndpoint = endpoint({
      secret: Schema.decodeUnknownSync(Schema.String)(stored.secret),
    });

    const outcome = await runWithFetch(
      sendTestWebhook(webhookDb(db), testEndpoint, { authSecret, now }),
      fetch,
    );

    expect(outcome.status).toBe("succeeded");
    expect(deliveries(db)[0]).toMatchObject({ event: "webhook.test", status: "succeeded" });
  });

  it("fails a stalled exchange at the configured deadline", async () => {
    const { db } = await setup();
    const fetch = (() => new Promise<Response>(() => {})) as typeof globalThis.fetch;

    await runWithFetch(
      dispatchWebhookEvent(
        webhookDb(db),
        { organizationId: "org-1", type: "device.enrolled", id: "evt_deadline" },
        { authSecret, now },
      ).pipe(withDeliveryConfig({ timeoutMs: 25 })),
      fetch,
    );

    expect(deliveries(db)[0]).toMatchObject({
      status: "failed",
      responseStatus: null,
      attempt: 1,
      error: "Webhook delivery timed out after 25ms",
    });
  });

  it("bounds endpoint fan-out to the configured concurrency", async () => {
    const db = await setupMany(4);
    let active = 0;
    let peak = 0;
    let release!: () => void;
    const gate = new Promise<void>((resolve) => {
      release = resolve;
    });
    const fetch = (async () => {
      active += 1;
      peak = Math.max(peak, active);
      await gate;
      active -= 1;

      return new Response("ok", { status: 200 });
    }) as typeof globalThis.fetch;

    const delivery = runWithFetch(
      dispatchWebhookEvent(
        webhookDb(db),
        { organizationId: "org-1", type: "device.enrolled", id: "evt_fanout" },
        { authSecret, now },
      ).pipe(withDeliveryConfig({ concurrency: 2 })),
      fetch,
    );

    // Wait until the fan-out is saturated, then let the in-flight requests
    // finish so the next two can start.
    await new Promise<void>((resolve) => {
      const check = () => (active >= 2 ? resolve() : setTimeout(check, 1));
      check();
    });
    expect(active).toBe(2);
    release();
    await delivery;

    expect(peak).toBe(2);
    expect(deliveries(db)).toHaveLength(4);
  });
});

describe("webhook backoff", () => {
  it("waits between retries instead of bursting the endpoint", async () => {
    const { db } = await setup();
    let calls = 0;
    let started!: () => void;
    const startedPromise = new Promise<void>((resolve) => {
      started = resolve;
    });
    const fetch: typeof globalThis.fetch = async () => {
      calls += 1;
      started();

      return new Response("nope", { status: 503 });
    };

    await Effect.runPromise(
      Effect.gen(function* () {
        const fiber = yield* Effect.forkChild(
          dispatchWebhookEvent(
            webhookDb(db),
            { organizationId: "org-1", type: "device.enrolled", id: "evt_backoff" },
            { authSecret, now },
          ).pipe(
            withDeliveryConfig({ attempts: 3, retryBaseDelayMs: 250 }),
            Effect.provide(transportLayer(fetch)),
            Effect.provide(WebhookDestinationPolicyTest),
          ),
          { startImmediately: true },
        );

        yield* Effect.promise(() => startedPromise);
        expect(calls).toBe(1);

        // The first retry waits at least 0.8x the base delay (200ms), so a
        // short wait must not produce another request.
        yield* Effect.sleep("20 millis");
        expect(calls).toBe(1);

        yield* Fiber.join(fiber);
      }),
    );

    expect(calls).toBe(3);
    expect(deliveries(db)[0]).toMatchObject({
      status: "failed",
      attempt: 3,
      responseStatus: 503,
      error: "Endpoint responded with HTTP 503",
    });
  });

  it("does not retry a permanent client error", async () => {
    const { db } = await setup();
    const { calls, fetch } = countingFetch(() => new Response("nope", { status: 400 }));

    await runWithFetch(
      dispatchWebhookEvent(
        webhookDb(db),
        { organizationId: "org-1", type: "device.enrolled", id: "evt_permanent" },
        { authSecret, now },
      ).pipe(withDeliveryConfig({ attempts: 3, retryBaseDelayMs: 1 })),
      fetch,
    );

    expect(calls).toHaveLength(1);
    expect(deliveries(db)[0]).toMatchObject({
      status: "failed",
      attempt: 1,
      responseStatus: 400,
    });
  });

  it.each([408, 425, 429])("retries HTTP %i with backoff", async (status) => {
    const { db } = await setup();
    const { calls, fetch } = countingFetch(() => new Response("busy", { status }));

    await runWithFetch(
      dispatchWebhookEvent(
        webhookDb(db),
        { organizationId: "org-1", type: "device.enrolled", id: `evt_retry_${status}` },
        { authSecret, now },
      ).pipe(withDeliveryConfig({ attempts: 2, retryBaseDelayMs: 0 })),
      fetch,
    );

    expect(calls).toHaveLength(2);
    expect(deliveries(db)[0]).toMatchObject({
      status: "failed",
      attempt: 2,
      responseStatus: status,
    });
  });

  it("retries a transport failure", async () => {
    const { db } = await setup();
    let calls = 0;
    const fetch: typeof globalThis.fetch = async () => {
      calls += 1;

      if (calls === 1) throw new Error("connection reset");

      return new Response("ok", { status: 200 });
    };

    await runWithFetch(
      dispatchWebhookEvent(
        webhookDb(db),
        { organizationId: "org-1", type: "device.enrolled", id: "evt_retry_transport" },
        { authSecret, now },
      ).pipe(withDeliveryConfig({ attempts: 2, retryBaseDelayMs: 0 })),
      fetch,
    );

    expect(calls).toBe(2);
    expect(deliveries(db)[0]).toMatchObject({ status: "succeeded", attempt: 2 });
  });

  it("does not retry a redirect", async () => {
    const { db } = await setup();
    const { calls, fetch } = countingFetch(() => new Response(null, { status: 302 }));

    await runWithFetch(
      dispatchWebhookEvent(
        webhookDb(db),
        { organizationId: "org-1", type: "device.enrolled", id: "evt_redirect" },
        { authSecret, now },
      ).pipe(withDeliveryConfig({ attempts: 3, retryBaseDelayMs: 0 })),
      fetch,
    );

    expect(calls).toHaveLength(1);
    expect(deliveries(db)[0]).toMatchObject({
      status: "failed",
      attempt: 1,
      responseStatus: 302,
    });
  });

  it("records the successful attempt after a transient failure", async () => {
    const { db } = await setup();
    let calls = 0;
    const fetch: typeof globalThis.fetch = async () => {
      calls += 1;

      return calls === 1
        ? new Response("nope", { status: 503 })
        : new Response("ok", { status: 200 });
    };

    await runWithFetch(
      dispatchWebhookEvent(
        webhookDb(db),
        { organizationId: "org-1", type: "device.enrolled", id: "evt_recovered" },
        { authSecret, now },
      ).pipe(withDeliveryConfig({ attempts: 3, retryBaseDelayMs: 0 })),
      fetch,
    );

    expect(calls).toBe(2);
    expect(deliveries(db)[0]).toMatchObject({ status: "succeeded", attempt: 2 });
    expect(endpoints(db)[0]).toMatchObject({ lastDeliveryStatus: "succeeded" });
  });
});

describe("webhook retries", () => {
  it("retries a failed delivery once and records the new attempt", async () => {
    const { db } = await setup();
    const [row] = endpoints(db);
    db.store[tableName(schema.webhookDelivery)] = [
      {
        __table: tableName(schema.webhookDelivery),
        id: "whd_1",
        endpointId: "wh_1",
        organizationId: "org-1",
        event: "device.enrolled",
        eventId: "evt_1",
        payload: {
          id: "evt_1",
          type: "device.enrolled",
          occurredAt: now.toISOString(),
          organizationId: "org-1",
          data: {},
        },
        status: "failed",
        attempt: 1,
        responseStatus: 500,
        error: "Endpoint responded with HTTP 500",
        createdAt: now,
      },
    ];
    const { calls, fetch } = countingFetch();

    const result = await runWithFetch(
      retryFailedWebhookDeliveries(webhookDb(db), {
        authSecret,
        now: new Date(now.getTime() + 60_000),
        maxAttempts: 3,
      }),
      fetch,
    );

    expect(result).toEqual({ retried: 1, succeeded: 1, failed: 0 });
    expect(calls).toHaveLength(1);
    expect(deliveries(db)[0]).toMatchObject({
      status: "succeeded",
      attempt: 2,
      responseStatus: 200,
      error: null,
    });
    expect(row).toBeDefined();
  });

it("retries the queue with a joined endpoint read", async () => {
    const { db } = await setup();
    db.store[tableName(schema.webhookDelivery)] = [
      {
        __table: tableName(schema.webhookDelivery),
        id: "whd_joined",
        endpointId: "wh_1",
        organizationId: "org-1",
        event: "device.enrolled",
        eventId: "evt_joined",
        payload: {
          id: "evt_joined",
          type: "device.enrolled",
          occurredAt: now.toISOString(),
          organizationId: "org-1",
          data: {},
        },
        status: "failed",
        attempt: 1,
        responseStatus: 500,
        error: "Endpoint responded with HTTP 500",
        createdAt: now,
      },
    ];
    const { fetch } = countingFetch();
    db.queries.length = 0;

    const result = await runWithFetch(
      retryFailedWebhookDeliveries(webhookDb(db), {
        authSecret,
        now: new Date(now.getTime() + 60_000),
        maxAttempts: 3,
      }),
      fetch,
    );

    expect(result).toEqual({ retried: 1, succeeded: 1, failed: 0 });
    expect(db.queries.map((query) => `${query.operation}:${query.table}`)).toEqual([
      `select:${tableName(schema.webhookDelivery)}`,
      `update:${tableName(schema.webhookDelivery)}`,
      `update:${tableName(schema.webhookEndpoint)}`,
    ]);
  });

  it("leaves exhausted rows alone", async () => {
    const { db } = await setup();
    db.store[tableName(schema.webhookDelivery)] = [
      {
        __table: tableName(schema.webhookDelivery),
        id: "whd_1",
        endpointId: "wh_1",
        organizationId: "org-1",
        event: "device.enrolled",
        eventId: "evt_1",
        payload: { id: "evt_1", type: "device.enrolled", organizationId: "org-1", data: {} },
        status: "failed",
        attempt: 3,
        responseStatus: 500,
        error: "nope",
        createdAt: now,
      },
    ];
    const { calls, fetch } = countingFetch();

    const result = await runWithFetch(
      retryFailedWebhookDeliveries(webhookDb(db), {
        authSecret,
        now,
        maxAttempts: 3,
      }),
      fetch,
    );

    expect(result.retried).toBe(0);
    expect(calls).toEqual([]);
  });
});
